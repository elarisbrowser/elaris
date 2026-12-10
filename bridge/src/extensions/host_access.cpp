#include "host_access.h"

#include <AK/HashMap.h>
#include <AK/Mutex.h>
#include <AK/Optional.h>
#include <AK/StringBuilder.h>

namespace Web::ElarisExtensions {

namespace {

// A Chrome match pattern for http(s): `<all_urls>`, or `<scheme>://<host>[:<port>]<path>`.
struct Pattern {
    enum class Scheme : u8 { Any, Http, Https };
    Scheme scheme{Scheme::Any};
    bool any_host{false};
    // `*.example.com` matches example.com and every subdomain of it.
    bool subdomains{false};
    String host;
    Optional<u16> port;
    String path{"/*"_string};
};

struct Entry {
    u64 generation{0};
    Vector<Pattern> patterns;
};

struct Table {
    Mutex lock;
    HashMap<String, Entry> entries;
    // The newest generation each extension was revoked at; nothing older is accepted again.
    HashMap<String, u64> floors;
};

// The service worker fetches on a thread of its own, so the table is read and written under a lock.
Table& table() {
    static auto& value = *new Table;
    return value;
}

Optional<Pattern> parse(StringView text) {
    Pattern pattern;
    if (text == "<all_urls>"sv) {
        pattern.any_host = true;
        return pattern;
    }
    auto separator = text.find("://"sv);
    if (!separator.has_value())
        return {};
    auto scheme = text.substring_view(0, *separator);
    if (scheme == "*"sv)
        pattern.scheme = Pattern::Scheme::Any;
    else if (scheme == "http"sv)
        pattern.scheme = Pattern::Scheme::Http;
    else if (scheme == "https"sv)
        pattern.scheme = Pattern::Scheme::Https;
    else
        return {};

    auto rest = text.substring_view(*separator + 3);
    auto slash = rest.find('/');
    if (!slash.has_value())
        return {};
    auto host_and_port = rest.substring_view(0, *slash);
    auto path = rest.substring_view(*slash);

    // An IPv6 host keeps its brackets and its colons; a port follows the closing bracket.
    Optional<size_t> colon;
    if (host_and_port.starts_with('[')) {
        auto close = host_and_port.find(']');
        if (!close.has_value())
            return {};
        if (*close + 1 < host_and_port.length()) {
            if (host_and_port[*close + 1] != ':')
                return {};
            colon = *close + 1;
        }
    } else {
        colon = host_and_port.find(':');
    }
    auto host = colon.has_value() ? host_and_port.substring_view(0, *colon) : host_and_port;
    if (colon.has_value()) {
        auto port = host_and_port.substring_view(*colon + 1);
        if (port != "*"sv) {
            auto number = port.to_number<u16>();
            if (!number.has_value())
                return {};
            pattern.port = number;
        }
    }
    if (host.is_empty())
        return {};
    if (host == "*"sv) {
        pattern.any_host = true;
    } else if (host.starts_with("*."sv)) {
        pattern.subdomains = true;
        host = host.substring_view(2);
    } else if (host.contains('*')) {
        return {};
    }
    pattern.host = host.to_ascii_lowercase_string();
    pattern.path = MUST(String::from_utf8(path));
    return pattern;
}

// `*` matches any run of characters, including none, and nothing else is special.
bool glob_matches(StringView glob, StringView text) {
    size_t g = 0, t = 0;
    Optional<size_t> star;
    size_t star_text = 0;
    while (t < text.length()) {
        if (g < glob.length() && glob[g] == '*') {
            star = g++;
            star_text = t;
        } else if (g < glob.length() && glob[g] == text[t]) {
            ++g;
            ++t;
        } else if (star.has_value()) {
            g = *star + 1;
            t = ++star_text;
        } else {
            return false;
        }
    }
    while (g < glob.length() && glob[g] == '*')
        ++g;
    return g == glob.length();
}

bool matches(Pattern const& pattern, URL::URL const& url) {
    auto scheme = url.scheme();
    if (scheme != "http"sv && scheme != "https"sv)
        return false;
    if (pattern.scheme == Pattern::Scheme::Http && scheme != "http"sv)
        return false;
    if (pattern.scheme == Pattern::Scheme::Https && scheme != "https"sv)
        return false;
    if (pattern.port.has_value() && url.port_or_default() != *pattern.port)
        return false;
    if (!pattern.any_host) {
        auto host = url.serialized_host().to_ascii_lowercase_string();
        if (pattern.subdomains) {
            auto dotted = MUST(String::formatted(".{}", pattern.host));
            if (host != pattern.host && !host.ends_with_bytes(dotted.bytes_as_string_view()))
                return false;
        } else if (host != pattern.host) {
            return false;
        }
    }
    // Chrome matches the path and the query together.
    StringBuilder path_and_query;
    path_and_query.append(url.serialize_path());
    if (auto query = url.query(); query.has_value()) {
        path_and_query.append('?');
        path_and_query.append(*query);
    }
    return glob_matches(pattern.path.bytes_as_string_view(), path_and_query.string_view());
}

} // namespace

void set_host_access(String const& extension, u64 generation, Vector<String> const& patterns) {
    Vector<Pattern> parsed;
    for (auto const& text : patterns) {
        if (parsed.size() >= maximum_host_patterns)
            break;
        if (text.bytes().size() > maximum_host_pattern_bytes)
            continue;
        if (auto pattern = parse(text.bytes_as_string_view()); pattern.has_value())
            parsed.append(pattern.release_value());
    }
    auto& state = table();
    MutexLocker locker(state.lock);
    if (generation < state.floors.get(extension).value_or(0))
        return;
    if (auto held = state.entries.get(extension); held.has_value() && held->generation > generation)
        return;
    state.entries.set(extension, {generation, move(parsed)});
}

void forget_host_access(String const& extension, u64 floor) {
    auto& state = table();
    MutexLocker locker(state.lock);
    auto& current = state.floors.ensure(extension, [] { return 0; });
    current = max(current, floor);
    state.entries.remove(extension);
}

bool host_access_allows(URL::Origin const& request_origin, URL::URL const& url) {
    // An opaque origin (a data: document, a sandbox) has no scheme or host to ask for, and is nobody's extension.
    if (request_origin.is_opaque() || request_origin.scheme() != "chrome-extension"sv)
        return false;
    auto extension = request_origin.host().serialize();
    auto& state = table();
    MutexLocker locker(state.lock);
    auto entry = state.entries.get(extension);
    if (!entry.has_value())
        return false;
    for (auto const& pattern : entry->patterns) {
        if (matches(pattern, url))
            return true;
    }
    return false;
}

bool host_pattern_matches(StringView pattern, URL::URL const& url) {
    auto parsed = parse(pattern);
    return parsed.has_value() && matches(*parsed, url);
}

} // namespace Web::ElarisExtensions
