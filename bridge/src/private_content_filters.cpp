#include "private_content_filters.h"

#include <AK/Checked.h>
#include <AK/StringBuilder.h>

#include <LibCore/File.h>
#include <LibCore/System.h>
#include <LibWebView/Application.h>
#include <LibWebView/WebContentClient.h>

namespace Elaris {

// Ladybird's own limit for the combined lists.
static constexpr size_t MAXIMUM_COMBINED_SIZE = 256 * MiB;

static ErrorOr<Core::AnonymousBuffer> build_rule_set(StringView private_rules) {
    auto const& paths = WebView::Application::browser_options().content_blocker_list_paths;
    auto custom_filters = WebView::Application::settings().custom_content_blocker_filters();

    Vector<ByteBuffer> lists;
    Checked<size_t> size = custom_filters.bytes().size();
    size += private_rules.length();
    size += 2;
    for (auto const& path : paths) {
        auto file = TRY(Core::File::open(path, Core::File::OpenMode::Read));
        size += TRY(file->size());
        size += 1;
        if (size.has_overflow() || size.value() > MAXIMUM_COMBINED_SIZE)
            return Error::from_string_literal("the content blocker lists are too large");
        lists.append(TRY(file->read_until_eof()));
    }

    StringBuilder rules;
    for (auto const& list : lists) {
        TRY(rules.try_append(StringView{list.bytes()}));
        TRY(rules.try_append('\n'));
    }
    TRY(rules.try_append(custom_filters));
    TRY(rules.try_append('\n'));
    TRY(rules.try_append(private_rules));
    TRY(rules.try_append('\n'));

    auto buffer = TRY(Core::AnonymousBuffer::create_with_size(rules.length()));
    rules.string_view().bytes().copy_to({buffer.data<u8>(), buffer.size()});
    return buffer;
}

static ByteString describe_list_files() {
    StringBuilder description;
    description.append("lists"sv);
    for (auto const& path : WebView::Application::browser_options().content_blocker_list_paths) {
        auto status = Core::System::stat(path);
        if (status.is_error())
            description.appendff("\n{}", path);
        else
            description.appendff("\n{} {} {} {}", path, status.value().st_ino, status.value().st_size,
                                 status.value().st_mtime);
    }
    return description.to_byte_string();
}

ErrorOr<void> PrivateContentFilters::set_rules(String rules) {
    auto buffer = TRY(build_rule_set(rules));
    m_rules = move(rules);
    send(move(buffer));
    // Private windows are back on the usual set, which Ladybird keeps current by itself.
    if (m_rules.is_empty())
        clear();
    return {};
}

void PrivateContentFilters::clear() {
    m_rules = {};
    m_buffer.clear();
    m_built_from = {};
    m_sent_to.clear();
}

void PrivateContentFilters::send_to(WebView::WebContentClient& client) {
    if (m_buffer.has_value() && m_sent_to.set(client.child_id()) == HashSetResult::InsertedNewEntry)
        client.async_set_content_blockers(*m_buffer);
}

void PrivateContentFilters::content_blocking_changed() {
    if (m_rules.is_empty() || WebView::Application::the().content_blocker_list_update_in_progress())
        return;
    // A list was downloaded or imported, which changes no setting.
    if (m_built_from != describe_list_files())
        rebuild();
}

// Ladybird's own observer was registered first, so it has already sent the usual set.
void PrivateContentFilters::content_blocker_settings_changed() {
    if (!m_rules.is_empty())
        rebuild();
}

void PrivateContentFilters::rebuild() {
    auto buffer = build_rule_set(m_rules);
    if (!buffer.is_error()) {
        send(buffer.release_value());
        return;
    }
    // Private windows keep the usual set, and new ones start with it, until the lists can be read again.
    warnln("Unable to apply the private content filters: {}", buffer.error());
    m_buffer.clear();
    m_built_from = {};
    m_sent_to.clear();
}

void PrivateContentFilters::send(Core::AnonymousBuffer buffer) {
    m_buffer = move(buffer);
    // During a download a file can be new before Ladybird has sent what is in it.
    m_built_from =
        WebView::Application::the().content_blocker_list_update_in_progress() ? ByteString{} : describe_list_files();
    m_sent_to.clear();
    WebView::WebContentClient::for_each_client([&](WebView::WebContentClient& client) {
        if (client.is_private() == WebView::IsPrivate::Yes)
            send_to(client);
        return IterationDecision::Continue;
    });
}

} // namespace Elaris
