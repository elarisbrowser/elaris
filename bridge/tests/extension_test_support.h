/* SPDX-License-Identifier: GPL-3.0-only */
#pragma once

// What the real-engine extension tests share: a deterministic loopback HTTP server that records what it was asked, a
// package provider for `chrome-extension://` files, and the event plumbing. The older extension tests carry their own
// copies; new ones use this.

#include <elaris_ladybird.h>

#include <arpa/inet.h>
#include <atomic>
#include <cctype>
#include <chrono>
#include <csignal>
#include <cstdio>
#include <cstring>
#include <functional>
#include <iostream>
#include <map>
#include <mutex>
#include <netinet/in.h>
#include <poll.h>
#include <set>
#include <string>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace extension_test {

inline bool check(int32_t result, char const* operation) {
    if (result == 0)
        return true;
    std::cerr << operation << " failed: " << elaris_ladybird_last_error() << '\n';
    return false;
}

inline bool fail(std::string const& what) {
    std::cerr << "FAIL: " << what << '\n';
    return false;
}

template <typename Done> bool wait_until(ElarisLadybird* bridge, std::chrono::milliseconds limit, Done done) {
    auto deadline = std::chrono::steady_clock::now() + limit;
    while (!done()) {
        if (std::chrono::steady_clock::now() > deadline)
            return false;
        if (elaris_ladybird_pump(bridge) != 0)
            return false;
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    return true;
}

inline void settle(ElarisLadybird* bridge, std::chrono::milliseconds duration) {
    wait_until(bridge, duration, [] { return false; });
}

inline std::string replace_all(std::string text, std::string const& from, std::string const& to) {
    for (size_t at = 0; (at = text.find(from, at)) != std::string::npos; at += to.size())
        text.replace(at, from.size(), to);
    return text;
}

/* encodeURIComponent, so a report can be looked for as a script sent it. */
inline std::string enc(std::string_view text) {
    std::string out;
    for (unsigned char c : text) {
        if (isalnum(c) || strchr("-_.!~*'()", c))
            out += static_cast<char>(c);
        else {
            char buffer[4];
            snprintf(buffer, sizeof buffer, "%%%02X", c);
            out += buffer;
        }
    }
    return out;
}

inline bool contains(std::string const& text, std::string_view part) {
    return text.find(part) != std::string::npos;
}

/* The package files of the test extensions, and the reports their scripts make by fetching `/report?key=value` from
 * their own package, which are counted here and never leave the process. */
struct Provider {
    struct File {
        std::string type;
        std::string body;
    };
    std::map<std::string, File> files;
    std::mutex lock;
    std::vector<std::string> reports_seen;
    std::string headers;
    std::string script_policy = "script-src 'self'; object-src 'self'";

    void add(std::string const& extension, std::string const& path, std::string body, std::string type) {
        files["chrome-extension://" + extension + "/" + path] = {std::move(type), std::move(body)};
    }

    unsigned reports(std::string_view needle) {
        std::lock_guard guard(lock);
        unsigned count = 0;
        for (auto const& url : reports_seen) {
            if (url.find(needle) != std::string::npos)
                ++count;
        }
        return count;
    }
    /* The value of the first report of `key`, URL-decoded only as far as the test needs: as sent. */
    std::string value_of(std::string const& key) {
        std::lock_guard guard(lock);
        auto prefix = "/report?" + key + "=";
        for (auto const& url : reports_seen) {
            if (auto at = url.find(prefix); at != std::string::npos)
                return url.substr(at + prefix.size());
        }
        return {};
    }
};

inline int32_t provide(void* context, ElarisExtensionResourceRequest const* request, ElarisExtensionResource* out) {
    auto& provider = *static_cast<Provider*>(context);
    std::string url = request->url;
    if (url.find("/report?") != std::string::npos) {
        std::lock_guard guard(provider.lock);
        provider.reports_seen.push_back(url);
        out->headers_json = R"([["Content-Type","text/plain"]])";
        out->body = reinterpret_cast<uint8_t const*>("ok");
        out->body_len = 2;
        return 0;
    }
    // A query selects nothing: `worker.js?port=1` is the file `worker.js`.
    auto without_query = url.substr(0, url.find('?'));
    auto file = provider.files.find(without_query);
    if (file == provider.files.end())
        return 1;
    provider.headers = std::string(R"([["Content-Type",")") + file->second.type + R"("],["Content-Security-Policy",")" +
                       provider.script_policy + R"("]])";
    out->headers_json = provider.headers.c_str();
    out->body = reinterpret_cast<uint8_t const*>(file->second.body.data());
    out->body_len = file->second.body.size();
    return 0;
}

/* How a streamed response is handed to the server: see `http_stream`. */
inline constexpr char stream_marker = '\x01';
inline constexpr char chunk_separator = '\x02';
inline constexpr int stream_pause_ms = 250;

/* One request as the server read it. */
struct Request {
    std::string method;
    std::string path;
    std::map<std::string, std::string> headers; /* lower-cased names */
    std::string body;
};

/* A deterministic HTTP/1.1 server on the loopback interface. The test supplies the routes: a handler returns the whole
 * response text, or an empty string to hang up without answering. `hold` makes a route wait until released, for
 * requests that must be in flight. Every request is recorded. */
class Server {
  public:
    using Handler = std::function<std::string(Request const&)>;

    bool start(Handler handler) {
        // A client that cancelled is a closed connection to write to, which must not end the test.
        signal(SIGPIPE, SIG_IGN);
        m_handler = std::move(handler);
        m_listener = socket(AF_INET, SOCK_STREAM, 0);
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        socklen_t length = sizeof address;
        if (m_listener < 0 || bind(m_listener, reinterpret_cast<sockaddr*>(&address), sizeof address) != 0 ||
            listen(m_listener, 64) != 0 || getsockname(m_listener, reinterpret_cast<sockaddr*>(&address), &length) != 0)
            return false;
        m_port = ntohs(address.sin_port);
        m_thread = std::thread([this] {
            while (!m_stop) {
                int client = accept(m_listener, nullptr, nullptr);
                if (client < 0)
                    break;
                std::lock_guard guard(m_connections_lock);
                m_connections.emplace_back([this, client] { serve(client); });
            }
        });
        return true;
    }

    ~Server() {
        m_stop = true;
        release_all();
        if (m_listener >= 0) {
            shutdown(m_listener, SHUT_RDWR);
            close(m_listener);
        }
        if (m_thread.joinable())
            m_thread.join();
        for (auto& connection : m_connections) {
            if (connection.joinable())
                connection.join();
        }
    }

    uint16_t port() const {
        return m_port;
    }
    /* `host` may be a name that resolves to the loopback interface, such as `localhost`. */
    std::string url(std::string const& path = "/", std::string const& host = "127.0.0.1") const {
        return "http://" + host + ":" + std::to_string(m_port) + path;
    }

    unsigned count(std::string const& path_prefix) {
        std::lock_guard guard(m_lock);
        unsigned n = 0;
        for (auto const& request : m_seen)
            n += request.path.starts_with(path_prefix);
        return n;
    }
    /* The last request whose path starts with `path_prefix`. */
    bool last(std::string const& path_prefix, Request& out) {
        std::lock_guard guard(m_lock);
        for (auto it = m_seen.rbegin(); it != m_seen.rend(); ++it) {
            if (it->path.starts_with(path_prefix)) {
                out = *it;
                return true;
            }
        }
        return false;
    }

    /* While held, a request for `path_prefix` is read, recorded and then left unanswered until released. */
    void hold(std::string const& path_prefix) {
        std::lock_guard guard(m_lock);
        m_held.insert(path_prefix);
    }
    void release(std::string const& path_prefix) {
        std::lock_guard guard(m_lock);
        m_held.erase(path_prefix);
    }
    void release_all() {
        std::lock_guard guard(m_lock);
        m_held.clear();
    }
    /* How many connections the server has seen closed by the client while a request was held: the proof that a
     * request was cancelled, not merely ignored. */
    unsigned abandoned() const {
        return m_abandoned;
    }

  private:
    void serve(int client) {
        Request request;
        if (!read_request(client, request)) {
            close(client);
            return;
        }
        {
            std::lock_guard guard(m_lock);
            m_seen.push_back(request);
        }
        if (is_held(request.path)) {
            // Wait to be released, noticing a client that went away.
            while (is_held(request.path) && !m_stop) {
                pollfd watch{client, POLLIN, 0};
                if (poll(&watch, 1, 20) > 0) {
                    char byte;
                    if (recv(client, &byte, 1, MSG_PEEK | MSG_DONTWAIT) == 0) {
                        ++m_abandoned;
                        close(client);
                        return;
                    }
                }
            }
        }
        auto response = m_handler(request);
        if (response.starts_with(stream_marker))
            send_stream(client, response.substr(1));
        else if (!response.empty())
            send_all(client, response);
        close(client);
    }

    /* `head` and then each chunk, with a pause before every chunk, as a chunked response. See `http_stream`. */
    static void send_stream(int client, std::string const& description) {
        size_t at = 0;
        bool first = true;
        while (at <= description.size()) {
            auto end = description.find(chunk_separator, at);
            auto piece = description.substr(at, end == std::string::npos ? std::string::npos : end - at);
            if (first) {
                if (!send_all(client, piece))
                    return;
                first = false;
            } else {
                std::this_thread::sleep_for(std::chrono::milliseconds(stream_pause_ms));
                char size[16];
                snprintf(size, sizeof size, "%zx\r\n", piece.size());
                if (!send_all(client, size + piece + "\r\n"))
                    return;
            }
            if (end == std::string::npos)
                break;
            at = end + 1;
        }
        send_all(client, "0\r\n\r\n");
    }

    bool is_held(std::string const& path) {
        std::lock_guard guard(m_lock);
        for (auto const& prefix : m_held) {
            if (path.starts_with(prefix))
                return true;
        }
        return false;
    }

    static bool send_all(int client, std::string const& data) {
        size_t sent = 0;
        while (sent < data.size()) {
            auto n = send(client, data.data() + sent, data.size() - sent, 0);
            if (n <= 0)
                return false;
            sent += static_cast<size_t>(n);
        }
        return true;
    }

    static bool read_request(int client, Request& out) {
        std::string data;
        char buffer[4096];
        size_t header_end = std::string::npos;
        while (header_end == std::string::npos) {
            auto n = recv(client, buffer, sizeof buffer, 0);
            if (n <= 0)
                return false;
            data.append(buffer, static_cast<size_t>(n));
            header_end = data.find("\r\n\r\n");
            if (data.size() > 1 << 20)
                return false;
        }
        auto head = data.substr(0, header_end);
        auto first_line = head.substr(0, head.find("\r\n"));
        auto space1 = first_line.find(' ');
        auto space2 = first_line.find(' ', space1 + 1);
        out.method = first_line.substr(0, space1);
        out.path = first_line.substr(space1 + 1, space2 - space1 - 1);
        size_t at = head.find("\r\n");
        while (at != std::string::npos && at + 2 < head.size()) {
            auto next = head.find("\r\n", at + 2);
            auto line = head.substr(at + 2, next == std::string::npos ? std::string::npos : next - at - 2);
            if (auto colon = line.find(':'); colon != std::string::npos) {
                auto name = line.substr(0, colon);
                for (auto& c : name)
                    c = static_cast<char>(tolower(c));
                auto value = line.substr(colon + 1);
                value.erase(0, value.find_first_not_of(' '));
                out.headers[name] = value;
            }
            at = next;
        }
        size_t want = out.headers.count("content-length") ? std::stoul(out.headers["content-length"]) : 0;
        out.body = data.substr(header_end + 4);
        while (out.body.size() < want) {
            auto n = recv(client, buffer, sizeof buffer, 0);
            if (n <= 0)
                return false;
            out.body.append(buffer, static_cast<size_t>(n));
        }
        return true;
    }

    int m_listener = -1;
    uint16_t m_port = 0;
    std::atomic<bool> m_stop{false};
    std::atomic<unsigned> m_abandoned{0};
    std::thread m_thread;
    Handler m_handler;
    std::mutex m_lock;
    std::vector<Request> m_seen;
    std::set<std::string> m_held;
    std::mutex m_connections_lock;
    std::vector<std::thread> m_connections;
};

/* A streamed response: the chunks go out one at a time, `stream_pause_ms` apart, as a chunked body. */
inline std::string http_stream(std::vector<std::string> const& chunks, std::string const& headers = {}) {
    std::string out(1, stream_marker);
    out += "HTTP/1.1 200 OK\r\n" + headers + "Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
    for (auto const& chunk : chunks)
        out += std::string(1, chunk_separator) + chunk;
    return out;
}

/* A response with a body and headers; `Content-Length` and `Connection: close` are added. */
inline std::string http(std::string const& status, std::string const& body = {}, std::string const& headers = {}) {
    return "HTTP/1.1 " + status + "\r\n" + headers + "Content-Length: " + std::to_string(body.size()) +
           "\r\nConnection: close\r\n\r\n" + body;
}

struct Events {
    std::map<uint64_t, std::string> title;
    std::map<uint64_t, unsigned> loads;
    std::map<uint64_t, std::string> probes;
    std::vector<std::pair<std::string, uint32_t>> workers;
    std::map<uint64_t, int32_t> answers;
    unsigned reloads = 0;
};

inline void on_event(void* context, ElarisLadybirdEvent const* event) {
    auto& events = *static_cast<Events*>(context);
    if (event->kind == ELARIS_LADYBIRD_TITLE)
        events.title[event->view_id] = event->text ? event->text : "";
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_PROBE)
        events.probes[event->request_id] = event->text ? event->text : "";
    else if (event->kind == ELARIS_LADYBIRD_LOADING && !event->value)
        ++events.loads[event->view_id];
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_WORKER)
        events.workers.emplace_back(event->text ? event->text : "", static_cast<uint32_t>(event->value));
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_EVENT)
        events.answers[event->request_id] = event->value;
    else if (event->kind == ELARIS_LADYBIRD_EXTENSION_RELOAD)
        ++events.reloads;
}

} // namespace extension_test
