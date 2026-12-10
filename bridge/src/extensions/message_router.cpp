#include "message_router.h"

#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/NeverDestroyed.h>
#include <AK/StringBuilder.h>

#include <LibCore/EventLoop.h>
#include <LibWebView/BrowsingSession.h>
#include <LibWebView/CanonicalDocument.h>
#include <LibWebView/CanonicalEnvironmentSettingsObject.h>
#include <LibWebView/WebContentClient.h>
#include <LibWebView/WebContentPage.h>
#include <LibWebView/WebWorkerClient.h>
#include <LibWebView/WorkerAgentManager.h>

namespace Elaris::Extensions {

// A receiver's port ids have this bit set and a sender's never do, so the two kinds of id cannot collide.
static constexpr u64 receiver_port_bit = 1ull << 63;

MessageRouter& MessageRouter::the() {
    static NeverDestroyed<MessageRouter> router;
    return *router;
}

void MessageRouter::set_hooks(RouterHooks hooks) {
    m_hooks = move(hooks);
}

// Checks that `text` is exactly one JSON value, by the grammar of RFC 8259, nested no deeper than `max_depth`. It
// builds nothing and recurses nowhere, so the text of a hostile renderer costs the browser time in proportion to its
// length and nothing else.
bool MessageRouter::is_valid_json(StringView text, size_t max_depth) {
    enum class Expect { Value, ValueOrEnd, KeyOrEnd, Key, Colon, CommaOrEnd, End };
    size_t i = 0;
    auto const n = text.length();
    Vector<char> stack;
    auto state = Expect::Value;

    auto skip_whitespace = [&] {
        while (i < n && (text[i] == ' ' || text[i] == '\t' || text[i] == '\n' || text[i] == '\r'))
            ++i;
    };
    auto is_digit = [&](size_t at) { return at < n && text[at] >= '0' && text[at] <= '9'; };
    auto is_hex = [&](size_t at) {
        return at < n && ((text[at] >= '0' && text[at] <= '9') || (text[at] >= 'a' && text[at] <= 'f') ||
                          (text[at] >= 'A' && text[at] <= 'F'));
    };
    auto string = [&]() -> bool {
        ++i; // the opening quote
        while (i < n) {
            auto c = static_cast<u8>(text[i]);
            if (c == '"') {
                ++i;
                return true;
            }
            if (c < 0x20)
                return false;
            if (c == '\\') {
                if (++i >= n)
                    return false;
                if (text[i] == 'u') {
                    for (int digit = 0; digit < 4; ++digit) {
                        if (!is_hex(++i))
                            return false;
                    }
                } else if (text[i] != '"' && text[i] != '\\' && text[i] != '/' && text[i] != 'b' && text[i] != 'f' &&
                           text[i] != 'n' && text[i] != 'r' && text[i] != 't') {
                    return false;
                }
            }
            ++i;
        }
        return false;
    };
    auto literal = [&](StringView word) -> bool {
        if (text.substring_view(i).starts_with(word)) {
            i += word.length();
            return true;
        }
        return false;
    };
    auto number = [&]() -> bool {
        if (i < n && text[i] == '-')
            ++i;
        if (!is_digit(i))
            return false;
        if (text[i] == '0')
            ++i;
        else
            while (is_digit(i))
                ++i;
        if (i < n && text[i] == '.') {
            if (!is_digit(++i))
                return false;
            while (is_digit(i))
                ++i;
        }
        if (i < n && (text[i] == 'e' || text[i] == 'E')) {
            ++i;
            if (i < n && (text[i] == '+' || text[i] == '-'))
                ++i;
            if (!is_digit(i))
                return false;
            while (is_digit(i))
                ++i;
        }
        return true;
    };
    auto after_value = [&] { state = stack.is_empty() ? Expect::End : Expect::CommaOrEnd; };

    while (true) {
        skip_whitespace();
        if (state == Expect::End)
            return i == n;
        if (i >= n)
            return false;
        auto c = text[i];
        switch (state) {
        case Expect::Value:
        case Expect::ValueOrEnd:
            if (state == Expect::ValueOrEnd && c == ']') {
                stack.take_last();
                ++i;
                after_value();
            } else if (c == '{' || c == '[') {
                if (stack.size() >= max_depth)
                    return false;
                stack.append(c);
                ++i;
                state = c == '{' ? Expect::KeyOrEnd : Expect::ValueOrEnd;
            } else {
                bool ok = c == '"'   ? string()
                          : c == 't' ? literal("true"sv)
                          : c == 'f' ? literal("false"sv)
                          : c == 'n' ? literal("null"sv)
                                     : number();
                if (!ok)
                    return false;
                after_value();
            }
            break;
        case Expect::KeyOrEnd:
            if (c == '}') {
                stack.take_last();
                ++i;
                after_value();
                break;
            }
            [[fallthrough]];
        case Expect::Key:
            if (c != '"' || !string())
                return false;
            state = Expect::Colon;
            break;
        case Expect::Colon:
            if (c != ':')
                return false;
            ++i;
            state = Expect::Value;
            break;
        case Expect::CommaOrEnd:
            if (c == ',') {
                ++i;
                state = stack.last() == '{' ? Expect::Key : Expect::Value;
            } else if ((c == '}' && stack.last() == '{') || (c == ']' && stack.last() == '[')) {
                stack.take_last();
                ++i;
                after_value();
            } else {
                return false;
            }
            break;
        case Expect::End:
            break;
        }
    }
}

MessageRouter::ContextRecord* MessageRouter::find(u64 context) {
    auto found = m_contexts.get(context);
    return found.has_value() ? *found : nullptr;
}

Optional<MessageRouter::ContextRecord const&> MessageRouter::context(u64 id) const {
    auto found = m_contexts.get(id);
    if (!found.has_value())
        return {};
    return **found;
}

size_t MessageRouter::context_count(String const& extension) const {
    size_t count = 0;
    for (auto const& entry : m_contexts) {
        if (entry.value->extension == extension)
            ++count;
    }
    return count;
}

bool MessageRouter::has_port(u64 context, u64 port) const {
    return m_ports.contains({context, port});
}

// The connection a message arrived on is the identity. A page's context is spoken for by the page process it was made
// for, and a worker's by the agent that is its own, so a renderer cannot speak for a context made for any other.
bool MessageRouter::speaks_for(Connection const& connection, ContextRecord const& record) const {
    if (record.kind == ContextKind::ServiceWorker)
        return connection.worker.has_value() && record.worker == connection.worker;
    return connection.page != nullptr && record.client.ptr() == connection.page;
}

void MessageRouter::add_context(NonnullOwnPtr<ContextRecord> record) {
    m_contexts.set(record->id, move(record));
}

static Optional<u64> private_session_of(WebView::WebContentClient const& client) {
    if (client.is_private() != WebView::IsPrivate::Yes)
        return {};
    return client.session().id();
}

Optional<MessageRouter::ContextRecord const&>
MessageRouter::open_page_context(WebView::WebContentClient& client, Web::PageId page_id,
                                 Web::HTML::EnvironmentId const& environment_id) {
    if (!m_hooks.info)
        return {};
    auto* page = client.page(page_id);
    if (!page)
        return {};
    // The environment must be a document this very process hosts, which is how the browser process knows it exists.
    auto environment = client.hosted_environment(environment_id);
    auto document = page->document_with_hosted_environment(environment_id);
    if (!environment.has_value() || !document.has_value())
        return {};
    auto const& origin = environment->origin();
    if (origin.is_opaque() || origin.scheme() != "chrome-extension"sv)
        return {};
    auto extension = origin.host().serialize();
    // Only the process pinned to the extension hosts its documents, so a page of one extension never speaks as another.
    if (client.hosted_extension() != extension)
        return {};
    auto info = m_hooks.info(extension);
    if (!info.has_value())
        return {};
    auto is_private = client.is_private() == WebView::IsPrivate::Yes;
    if (is_private && !info->allowed_in_private)
        return {};
    if (context_count(extension) >= m_limits.max_contexts_per_extension)
        return {};

    // One context per document: a document that asks again gets the one it has.
    for (auto const& entry : m_contexts) {
        auto const& existing = *entry.value;
        if (existing.kind == ContextKind::ExtensionPage && existing.document == document->id() &&
            existing.client.ptr() == &client)
            return existing;
    }

    auto record = make<ContextRecord>();
    record->id = ++m_next_context;
    record->kind = ContextKind::ExtensionPage;
    record->extension = extension;
    record->generation = info->generation;
    record->client = client.make_weak_ptr<WebView::WebContentClient>();
    record->document = document->id();
    record->url = document->creation_url();
    record->is_private = is_private;
    record->private_session = private_session_of(client);
    auto& added = *record;
    add_context(move(record));
    return added;
}

Optional<MessageRouter::ContextRecord const&> MessageRouter::open_worker_context(Web::HTML::WorkerAgentId agent,
                                                                                 WebView::WebContentClient& process) {
    if (!m_hooks.info || !m_hooks.current_worker)
        return {};
    auto const extension = process.hosted_extension();
    if (!extension.has_value())
        return {};
    // Only the extension's current worker has a context, so a worker that was replaced and has not yet gone cannot
    // speak for the one that took its place.
    u64 generation = 0;
    auto current = m_hooks.current_worker(*extension, generation);
    if (!current.has_value() || *current != agent)
        return {};
    auto info = m_hooks.info(*extension);
    if (!info.has_value())
        return {};

    for (auto const& entry : m_contexts) {
        if (entry.value->kind == ContextKind::ServiceWorker && entry.value->worker == agent)
            return *entry.value;
    }

    auto record = make<ContextRecord>();
    record->id = ++m_next_context;
    record->kind = ContextKind::ServiceWorker;
    record->extension = *extension;
    record->generation = generation;
    record->worker = agent;
    record->url = URL::URL{};
    auto& added = *record;
    add_context(move(record));
    // What waited for the worker is delivered once this call has returned, so the worker has its context before it is
    // sent a message for it.
    Core::deferred_invoke([this, id = added.id] {
        if (auto* worker = find(id))
            flush_waiting(*worker);
    });
    return added;
}

Optional<MessageRouter::ContextRecord const&>
MessageRouter::register_content_context(WebView::WebContentClient& client, Web::PageId,
                                        Web::HTML::CrossProcessId document, URL::URL const& document_url,
                                        bool is_private, String const& extension, u64 generation) {
    if (context_count(extension) >= m_limits.max_contexts_per_extension)
        return {};
    for (auto const& entry : m_contexts) {
        auto const& existing = *entry.value;
        if (existing.kind == ContextKind::ContentScript && existing.extension == extension &&
            existing.document == document && existing.client.ptr() == &client && existing.generation == generation)
            return existing;
    }
    auto record = make<ContextRecord>();
    record->id = ++m_next_context;
    record->kind = ContextKind::ContentScript;
    record->extension = extension;
    record->generation = generation;
    record->client = client.make_weak_ptr<WebView::WebContentClient>();
    record->document = document;
    record->url = document_url;
    record->is_private = is_private;
    record->private_session = private_session_of(client);
    auto& added = *record;
    add_context(move(record));
    return added;
}

// Content scripts are never receivers of `runtime` messages: Chrome sends those to a tab with `tabs.sendMessage`, which
// Elaris does not have. Nothing crosses extensions, and nothing crosses between two private sessions.
bool MessageRouter::eligible_receiver(ContextRecord const& from, ContextRecord const& to) const {
    if (to.id == from.id || to.extension != from.extension || to.kind == ContextKind::ContentScript)
        return false;
    if (from.private_session.has_value() && to.private_session.has_value() &&
        from.private_session != to.private_session)
        return false;
    if (to.kind == ContextKind::ServiceWorker && m_hooks.current_worker) {
        u64 generation = 0;
        auto current = m_hooks.current_worker(to.extension, generation);
        if (!current.has_value() || current != to.worker || generation != to.generation)
            return false;
    }
    return true;
}

static String hex_id(Web::HTML::CrossProcessId const& id) {
    return MUST(String::formatted("{:016x}{:016x}", id.namespace_id, id.local_id));
}

// What a receiver is told about who sent: made here from the sender's own record, never from anything the sender said.
String MessageRouter::sender_json(ContextRecord const& sender) const {
    JsonObject object;
    object.set("id"sv, sender.extension);
    if (sender.kind != ContextKind::ServiceWorker) {
        object.set("url"sv, sender.url.serialize(URL::ExcludeFragment::No));
        object.set("origin"sv, sender.url.origin().serialize());
        object.set("frameId"sv, sender.frame_id);
        if (sender.document.has_value()) {
            object.set("documentId"sv, hex_id(*sender.document));
            object.set("documentLifecycle"sv, "active"sv);
        }
    } else {
        object.set("origin"sv, MUST(String::formatted("chrome-extension://{}", sender.extension)));
    }
    return object.serialized();
}

// Only the browser process sends to a context, and only after finding it in its own table.
void MessageRouter::deliver_channel(ContextRecord& to, u64 port, Channel const& channel, String const& message,
                                    String const& sender) {
    if (to.kind == ContextKind::ServiceWorker) {
        if (auto* client = to.worker.has_value()
                               ? WebView::WorkerAgentManager::the().extension_worker_client(*to.worker)
                               : nullptr)
            client->async_elaris_extension_deliver_channel(to.id, port, channel.name, channel.is_one_shot, message,
                                                           sender);
    } else if (to.client) {
        to.client->async_elaris_extension_deliver_channel(to.id, port, channel.name, channel.is_one_shot, message,
                                                          sender);
    }
}

void MessageRouter::deliver_message(ContextRecord& to, u64 port, String const& message) {
    if (to.kind == ContextKind::ServiceWorker) {
        if (auto* client = to.worker.has_value()
                               ? WebView::WorkerAgentManager::the().extension_worker_client(*to.worker)
                               : nullptr)
            client->async_elaris_extension_deliver_message(to.id, port, message);
        note_worker_activity(to);
    } else if (to.client) {
        to.client->async_elaris_extension_deliver_message(to.id, port, message);
    }
}

// As in Chromium, a message through a port restarts the worker's idle timer, whichever way it goes. Opening a port does
// not, and nothing here keeps the worker up longer than that: the hold is released at once.
void MessageRouter::note_worker_activity(ContextRecord const& worker) {
    if (!m_hooks.acquire_hold || !m_hooks.release_hold)
        return;
    if (auto hold = m_hooks.acquire_hold(worker.extension); hold.has_value())
        m_hooks.release_hold(worker.extension, *hold);
}

void MessageRouter::deliver_storage_response(ContextRecord& to, u64 request, String const& response) {
    if (to.kind == ContextKind::ServiceWorker) {
        if (auto* client = to.worker.has_value()
                               ? WebView::WorkerAgentManager::the().extension_worker_client(*to.worker)
                               : nullptr)
            client->async_elaris_extension_storage_response(to.id, request, response);
    } else if (to.client) {
        to.client->async_elaris_extension_storage_response(to.id, request, response);
    }
}

void MessageRouter::deliver_storage_changed(ContextRecord& to, String const& area, String const& changes) {
    if (to.kind == ContextKind::ServiceWorker) {
        if (auto* client = to.worker.has_value()
                               ? WebView::WorkerAgentManager::the().extension_worker_client(*to.worker)
                               : nullptr)
            client->async_elaris_extension_storage_changed(to.id, area, changes);
        note_worker_activity(to);
    } else if (to.client) {
        to.client->async_elaris_extension_storage_changed(to.id, area, changes);
    }
}

// Folds a later change into an earlier one for the same area: the first old value and the last new value survive.
static void merge_storage_changes(JsonObject& into, JsonObject const& later) {
    later.for_each_member([&](String const& key, JsonValue const& change) {
        if (!change.is_object())
            return;
        auto merged = JsonObject{};
        if (auto earlier = into.get_object(key); earlier.has_value()) {
            if (auto old_value = earlier->get("oldValue"sv); old_value.has_value())
                merged.set("oldValue"sv, *old_value);
        } else if (auto old_value = change.as_object().get("oldValue"sv); old_value.has_value()) {
            merged.set("oldValue"sv, *old_value);
        }
        if (auto new_value = change.as_object().get("newValue"sv); new_value.has_value())
            merged.set("newValue"sv, *new_value);
        // A key set and removed again while the worker slept describes nothing, so it is not kept.
        if (merged.is_empty())
            into.remove(key);
        else
            into.set(key, move(merged));
    });
}

// What a worker that was asleep when a change was made hears of it, once it has its context and so its listeners.
void MessageRouter::flush_storage_events(ContextRecord& worker) {
    auto pending = m_pending_storage_events.get(worker.extension);
    if (!pending.has_value())
        return;
    auto events = move(*pending);
    m_pending_storage_events.remove(worker.extension);
    // A worker of an older generation hears nothing: its registration has been replaced.
    auto info = m_hooks.info ? m_hooks.info(worker.extension) : Optional<ExtensionInfo>{};
    if (!info.has_value() || info->generation != worker.generation)
        return;
    for (auto const& event : events)
        deliver_storage_changed(worker, event.key, event.value.serialized());
}

void MessageRouter::storage_request(Connection const& from, u64 context_id, u64 request_id, String request_json) {
    auto* caller = find(context_id);
    if (!caller || !speaks_for(from, *caller))
        return;
    // The caller is waiting for an answer, which it gets whatever happens; a refusal tells it nothing it could not
    // know.
    auto refuse = [&](StringView message) {
        JsonObject error;
        error.set("error"sv, message);
        deliver_storage_response(*caller, request_id, error.serialized());
    };
    if (!m_hooks.info || !m_hooks.storage)
        return refuse("Storage is not available."sv);
    auto info = m_hooks.info(caller->extension);
    if (!info.has_value() || info->generation != caller->generation)
        return refuse("Extension context invalidated."sv);
    if (request_json.bytes().size() > m_limits.max_storage_request_bytes ||
        !is_valid_json(request_json.bytes_as_string_view(), m_limits.max_json_depth))
        return refuse("Malformed storage request."sv);
    auto parsed = JsonValue::from_string(request_json);
    if (parsed.is_error() || !parsed.value().is_object())
        return refuse("Malformed storage request."sv);
    auto request = parsed.value().as_object();

    // A worker says it listens for changes, so a change made while it sleeps wakes it. Nothing is stored or answered.
    if (request.has("listen"sv)) {
        if (caller->kind == ContextKind::ServiceWorker)
            m_storage_listening.set(caller->extension);
        return;
    }
    auto const is_action_open_popup =
        request.get_string("api"sv) == "action"sv && request.get_string("method"sv) == "openPopup"sv;
    if (is_action_open_popup) {
        if (caller->kind == ContextKind::ContentScript || request_id == 0)
            return refuse("This context cannot open an extension action popup."sv);
        // These identifiers come from the router's authenticated call, never from the renderer's JSON.
        request.set("contextId"sv, caller->id);
        request.set("requestId"sv, request_id);
    }
    // Who is calling is the browser's to say. Content scripts are the untrusted contexts of an extension.
    request.set("trusted"sv, caller->kind != ContextKind::ContentScript);
    auto area = request.get_string("area"sv).value_or(String{});
    Optional<u64> worker_hold;
    if (is_action_open_popup && caller->kind == ContextKind::ServiceWorker) {
        worker_hold = m_hooks.acquire_hold ? m_hooks.acquire_hold(caller->extension) : Optional<u64>{};
        if (!worker_hold.has_value())
            return refuse("The extension worker is no longer available."sv);
    }
    // The host may revoke the extension from its callback, which ends this context: look it up again afterwards.
    auto const caller_id = caller->id;
    auto const caller_extension = caller->extension;
    auto answer_text = m_hooks.storage(caller->extension, request.serialized());
    caller = find(caller_id);
    if (!caller) {
        if (worker_hold.has_value() && m_hooks.release_hold)
            m_hooks.release_hold(caller_extension, *worker_hold);
        return;
    }

    auto answer = JsonValue::from_string(answer_text);
    auto ok = !answer.is_error() && answer.value().is_object() ? answer.value().as_object().get_object("ok"sv)
                                                               : Optional<JsonObject const&>{};
    bool deferred = ok.has_value() && ok->get_bool("pending"sv).value_or(false);
    if (deferred) {
        auto existing_requests = m_pending_host_requests.get(caller_id);
        if (!is_action_open_popup || (existing_requests.has_value() && existing_requests->contains(request_id))) {
            if (worker_hold.has_value() && m_hooks.release_hold)
                m_hooks.release_hold(caller->extension, *worker_hold);
            return refuse("The host cannot defer this request."sv);
        }
        auto current = m_hooks.info ? m_hooks.info(caller->extension) : Optional<ExtensionInfo>{};
        if (!current.has_value() || current->generation != caller->generation) {
            if (worker_hold.has_value() && m_hooks.release_hold)
                m_hooks.release_hold(caller->extension, *worker_hold);
            return refuse("Extension context invalidated."sv);
        }
        auto& requests = m_pending_host_requests.ensure(caller_id);
        requests.set(request_id, PendingHostRequest{.extension = caller->extension,
                                                    .generation = caller->generation,
                                                    .worker_hold = worker_hold});
        return;
    }
    if (caller->kind == ContextKind::ServiceWorker && !is_action_open_popup)
        note_worker_activity(*caller);
    if (worker_hold.has_value() && m_hooks.release_hold)
        m_hooks.release_hold(caller->extension, *worker_hold);
    if (!answer.is_error() && answer.value().is_object()) {
        auto const& changes = answer.value().as_object().get_object("changes"sv);
        if (changes.has_value() && !changes->is_empty()) {
            auto changes_text = changes->serialized();
            auto trusted_only = answer.value().as_object().get_string("access"sv) == "TRUSTED_CONTEXTS"sv;
            bool worker_open = false;
            Vector<u64> recipients;
            for (auto const& entry : m_contexts) {
                auto const& to = *entry.value;
                if (to.extension != caller->extension || to.generation != info->generation)
                    continue;
                if (to.kind == ContextKind::ServiceWorker) {
                    u64 generation = 0;
                    auto current = m_hooks.current_worker ? m_hooks.current_worker(to.extension, generation)
                                                          : Optional<Web::HTML::WorkerAgentId>{};
                    if (!current.has_value() || current != to.worker || generation != to.generation)
                        continue;
                    worker_open = true;
                } else if (trusted_only && to.kind == ContextKind::ContentScript) {
                    continue;
                }
                recipients.append(to.id);
            }
            // The caller hears of it too, before its answer, as it does in Chrome.
            for (auto id : recipients) {
                if (auto* to = find(id))
                    deliver_storage_changed(*to, area, changes_text);
            }
            // The worker is not running: it hears of the change when it has started, if it listened the last time.
            if (!worker_open && caller->kind != ContextKind::ServiceWorker &&
                m_storage_listening.contains(caller->extension) && m_hooks.wake_worker) {
                if (m_hooks.wake_worker(caller->extension))
                    merge_storage_changes(m_pending_storage_events.ensure(caller->extension).ensure(area), *changes);
            }
        }
    }
    deliver_storage_response(*caller, request_id, answer_text);
}

bool MessageRouter::complete_host_request(u64 context_id, u64 request_id, String const& response) {
    auto context_requests = m_pending_host_requests.get(context_id);
    if (!context_requests.has_value())
        return false;
    auto pending = context_requests->take(request_id);
    if (!pending.has_value())
        return false;
    auto request = move(pending.value());
    if (context_requests->is_empty())
        m_pending_host_requests.remove(context_id);

    auto release_worker_hold = [&] {
        if (request.worker_hold.has_value() && m_hooks.release_hold)
            m_hooks.release_hold(request.extension, *request.worker_hold);
    };
    auto* caller = find(context_id);
    auto info = caller && m_hooks.info ? m_hooks.info(caller->extension) : Optional<ExtensionInfo>{};
    if (!caller || caller->extension != request.extension || caller->generation != request.generation ||
        !info.has_value() || info->generation != request.generation) {
        release_worker_hold();
        return false;
    }
    deliver_storage_response(*caller, request_id, response);
    release_worker_hold();
    return true;
}

void MessageRouter::disconnect(ContextRecord& to, u64 port, DisconnectReason reason, String const& error) {
    if (to.kind == ContextKind::ServiceWorker) {
        if (auto* client = to.worker.has_value()
                               ? WebView::WorkerAgentManager::the().extension_worker_client(*to.worker)
                               : nullptr)
            client->async_elaris_extension_disconnect_port(to.id, port, static_cast<u8>(reason), error);
    } else if (to.client) {
        to.client->async_elaris_extension_disconnect_port(to.id, port, static_cast<u8>(reason), error);
    }
}

u64 MessageRouter::ports_of(u64 context) const {
    u64 count = 0;
    for (auto const& entry : m_ports) {
        if (entry.key.context == context)
            ++count;
    }
    return count;
}

bool MessageRouter::within_limits(ContextRecord const& record, size_t new_ports) const {
    return ports_of(record.id) + new_ports <= m_limits.max_ports_per_context;
}

void MessageRouter::release_hold(Channel& channel) {
    if (channel.hold.has_value() && m_hooks.release_hold)
        m_hooks.release_hold(channel.extension, *channel.hold);
    channel.hold = {};
}

// Ends the channel: tells the sender, if it is still there and not already answered, and forgets every end.
void MessageRouter::finish(Channel& channel, DisconnectReason toward_sender, String const& error) {
    auto id = channel.id;
    if (channel.sender.open) {
        if (auto* sender = find(channel.sender.context))
            disconnect(*sender, channel.sender.port, toward_sender, error);
    }
    m_ports.remove({channel.sender.context, channel.sender.port});
    for (auto& receiver : channel.receivers)
        m_ports.remove({receiver.context, receiver.port});
    release_hold(channel);
    if (auto waiting = m_waiting.get(channel.extension); waiting.has_value())
        waiting->remove_all_matching([&](u64 candidate) { return candidate == id; });
    m_channels.remove(id);
}

void MessageRouter::open_channel(Connection const& from, u64 context_id, u64 port, String target, String name,
                                 bool is_one_shot, String message) {
    auto* sender = find(context_id);
    if (!sender || !speaks_for(from, *sender))
        return;
    // A port id is the sender's to choose, below the receivers' range, and each is greater than the last, so no id is
    // ever used twice in a context.
    if (port == 0 || (port & receiver_port_bit) != 0 || port <= sender->last_port)
        return;
    sender->last_port = port;
    // Messaging another extension is external messaging, which needs the other's `externally_connectable` and is not
    // implemented. It is not routed, and looks to the sender like an extension with nobody listening.
    if (!target.is_empty() && target != sender->extension) {
        disconnect(*sender, port, DisconnectReason::NoReceiver);
        return;
    }
    // The sender is the context's own, so telling it the limit reveals nothing; ignoring it would leave its promise or
    // callback unsettled for good.
    if (name.bytes().size() > m_limits.max_port_name_bytes || message.bytes().size() > m_limits.max_message_bytes ||
        !is_valid_json(message, m_limits.max_json_depth)) {
        disconnect(*sender, port, DisconnectReason::Error, "The message or port name exceeds a limit."_string);
        return;
    }

    // The request waits for its answer in a table, so a context cannot make the browser hold more than its share.
    if (!within_limits(*sender, 1)) {
        disconnect(*sender, port, DisconnectReason::NoReceiver);
        return;
    }

    auto channel = make<Channel>();
    channel->id = ++m_next_channel;
    channel->extension = sender->extension;
    channel->name = move(name);
    channel->is_one_shot = is_one_shot;
    channel->sender = {.context = sender->id, .port = port};
    auto& added = *channel;
    m_channels.set(added.id, move(channel));
    m_ports.set({sender->id, port}, added.id);

    auto const sender_text = sender_json(*sender);
    bool has_worker = false;
    Vector<ContextRecord*> receivers;
    for (auto& entry : m_contexts) {
        if (eligible_receiver(*sender, *entry.value) && within_limits(*entry.value, 1)) {
            receivers.append(entry.value.ptr());
            has_worker |= entry.value->kind == ContextKind::ServiceWorker;
        }
    }

    // A message to an extension whose worker is asleep starts it. The message waits for the worker's script to have
    // run, so the listeners it added are there to take it, and the worker is held until the request is over.
    if (!has_worker && sender->kind != ContextKind::ServiceWorker && m_hooks.wake_worker) {
        auto& waiting = m_waiting.ensure(added.extension);
        if (waiting.size() < m_limits.max_pending_wakes && m_hooks.wake_worker(added.extension)) {
            added.waiting_for_worker = true;
            added.first_message = message;
            waiting.append(added.id);
            if (m_hooks.acquire_hold)
                added.hold = m_hooks.acquire_hold(added.extension);
        }
    }
    if (has_worker && m_hooks.acquire_hold && is_one_shot)
        added.hold = m_hooks.acquire_hold(added.extension);

    if (receivers.is_empty() && !added.waiting_for_worker) {
        finish(added, DisconnectReason::NoReceiver);
        return;
    }
    for (auto* receiver : receivers) {
        auto receiver_port = receiver_port_bit | ++m_next_receiver_port;
        added.receivers.append({.context = receiver->id, .port = receiver_port});
        m_ports.set({receiver->id, receiver_port}, added.id);
        deliver_channel(*receiver, receiver_port, added, message, sender_text);
    }
}

void MessageRouter::flush_waiting(ContextRecord& worker) {
    flush_storage_events(worker);
    auto waiting = m_waiting.get(worker.extension);
    if (!waiting.has_value())
        return;
    auto ids = move(*waiting);
    m_waiting.remove(worker.extension);
    for (auto id : ids) {
        auto found = m_channels.get(id);
        if (!found.has_value())
            continue;
        auto& channel = **found;
        auto* sender = find(channel.sender.context);
        // A channel that cannot be delivered is finished, which releases its hold and tells the sender.
        if (!sender || !eligible_receiver(*sender, worker) || !within_limits(worker, 1)) {
            finish(channel, DisconnectReason::NoReceiver);
            continue;
        }
        channel.waiting_for_worker = false;
        // The worker may not have existed when the request was made, so it could not be held then.
        if (channel.is_one_shot && !channel.hold.has_value() && m_hooks.acquire_hold)
            channel.hold = m_hooks.acquire_hold(channel.extension);
        auto port = receiver_port_bit | ++m_next_receiver_port;
        channel.receivers.append({.context = worker.id, .port = port});
        m_ports.set({worker.id, port}, channel.id);
        deliver_channel(worker, port, channel, channel.first_message, sender_json(*sender));
        channel.first_message = {};
        // Then what the sender posted while it waited, in order.
        auto queued = move(channel.queued_messages);
        channel.queued_bytes = 0;
        for (auto const& message : queued)
            deliver_message(worker, port, message);
        // A connection does not keep the worker up once it has been delivered; only a request waiting for an answer
        // does.
        if (!channel.is_one_shot)
            release_hold(channel);
    }
}

void MessageRouter::post_message(Connection const& from, u64 context_id, u64 port, String message) {
    auto* speaker = find(context_id);
    if (!speaker || !speaks_for(from, *speaker))
        return;
    auto key = m_ports.get({context_id, port});
    if (!key.has_value())
        return;
    auto found = m_channels.get(*key);
    if (!found.has_value())
        return;
    auto& channel = **found;
    if (message.bytes().size() > m_limits.max_message_bytes || !is_valid_json(message, m_limits.max_json_depth))
        return;
    if (speaker->kind == ContextKind::ServiceWorker)
        note_worker_activity(*speaker);

    bool from_sender = channel.sender.context == context_id && channel.sender.port == port;
    if (from_sender) {
        // A one-off request carries its one message in the request, so a second is not part of the protocol.
        if (channel.is_one_shot)
            return;
        // A connection whose worker is still starting keeps what is posted, up to what one message may be, and hands it
        // over once the worker has the port.
        if (channel.waiting_for_worker) {
            channel.queued_bytes += message.bytes().size();
            if (channel.queued_bytes > m_limits.max_message_bytes) {
                // Receivers that already have the connection are told it is over, as well as the sender.
                for (auto& receiver : channel.receivers) {
                    if (receiver.open) {
                        if (auto* to = find(receiver.context))
                            disconnect(*to, receiver.port, DisconnectReason::Error,
                                       "Too many messages were posted before the worker started."_string);
                    }
                }
                return finish(channel, DisconnectReason::Error,
                              "Too many messages were posted before the worker started."_string);
            }
            // The worker gets a copy when it starts; receivers that are already there get this one now, below.
            channel.queued_messages.append(message);
        }
        for (auto& receiver : channel.receivers) {
            if (!receiver.open)
                continue;
            if (auto* to = find(receiver.context))
                deliver_message(*to, receiver.port, message);
        }
        return;
    }

    End* end = nullptr;
    for (auto& receiver : channel.receivers) {
        if (receiver.context == context_id && receiver.port == port && receiver.open)
            end = &receiver;
    }
    if (!end)
        return;
    auto* to = find(channel.sender.context);
    if (!to)
        return;
    if (!channel.is_one_shot) {
        deliver_message(*to, channel.sender.port, message);
        return;
    }
    // The first answer to a one-off request is the answer; the receivers that did not give it are told the request is
    // over, and a second answer finds nothing to deliver to.
    if (channel.responded)
        return;
    channel.responded = true;
    deliver_message(*to, channel.sender.port, message);
    for (auto& receiver : channel.receivers) {
        if (receiver.context == context_id && receiver.port == port)
            continue;
        if (auto* other = find(receiver.context))
            disconnect(*other, receiver.port, DisconnectReason::Closed);
    }
    channel.sender.open = false;
    finish(channel, DisconnectReason::Closed);
}

void MessageRouter::end_closed(Channel& channel, u64 context, u64 port, DisconnectReason reported, String error) {
    if (channel.sender.context == context && channel.sender.port == port) {
        // The sender is going: every receiver is told, and the request or connection is over.
        channel.sender.open = false;
        for (auto& receiver : channel.receivers) {
            if (receiver.open) {
                if (auto* to = find(receiver.context))
                    disconnect(*to, receiver.port, DisconnectReason::Closed);
            }
        }
        finish(channel, DisconnectReason::Closed);
        return;
    }
    // A listener that failed ends the whole request, and the sender is told what it said. The other receivers are told
    // it is over.
    if (reported == DisconnectReason::Error && channel.is_one_shot && !channel.responded) {
        for (auto& receiver : channel.receivers) {
            if (receiver.context == context && receiver.port == port)
                continue;
            if (auto* to = find(receiver.context))
                disconnect(*to, receiver.port, DisconnectReason::Closed);
        }
        finish(channel, DisconnectReason::Error, error);
        return;
    }
    bool any_open = false;
    for (auto& receiver : channel.receivers) {
        if (receiver.context == context && receiver.port == port) {
            receiver.open = false;
            m_ports.remove({context, port});
        }
        any_open |= receiver.open;
    }
    // Only a receiver that said nothing was listening is not counted as having listened.
    if (reported != DisconnectReason::NoReceiver)
        channel.a_receiver_listened = true;
    if (any_open || channel.waiting_for_worker)
        return;
    DisconnectReason toward_sender;
    if (!channel.a_receiver_listened)
        toward_sender = DisconnectReason::NoReceiver;
    else
        toward_sender =
            channel.is_one_shot && !channel.responded ? DisconnectReason::NoResponse : DisconnectReason::Closed;
    finish(channel, toward_sender);
}

void MessageRouter::close_port(Connection const& from, u64 context_id, u64 port, u8 reason, String error) {
    auto* speaker = find(context_id);
    if (!speaker || !speaks_for(from, *speaker))
        return;
    auto key = m_ports.get({context_id, port});
    if (!key.has_value())
        return;
    auto found = m_channels.get(*key);
    if (!found.has_value())
        return;
    // The renderer's reason chooses among the three the router knows; anything else is an ordinary disconnect.
    auto reported = reason <= static_cast<u8>(DisconnectReason::Error) ? static_cast<DisconnectReason>(reason)
                                                                       : DisconnectReason::Closed;
    // The text is a renderer's: bounded, and only an error carries it.
    if (reported != DisconnectReason::Error || error.bytes().size() > m_limits.max_error_bytes)
        error = {};
    end_closed(**found, context_id, port, reported, move(error));
}

void MessageRouter::close_context_from(Connection const& from, u64 context_id) {
    auto* speaker = find(context_id);
    if (!speaker || !speaks_for(from, *speaker))
        return;
    remove_context(context_id);
}

// A context is over, however the browser process learned it. What it was in the middle of ends with it: ports it held
// close, requests that were waiting on it fail, and the other ends are told.
void MessageRouter::remove_context(u64 id) {
    Vector<u64> ports;
    for (auto const& entry : m_ports) {
        if (entry.key.context == id)
            ports.append(entry.key.port);
    }
    // The renderer is told, so it lets go of what the context held. A worker needs no telling: its process goes with
    // it.
    if (auto* record = find(id); record && record->client && record->kind != ContextKind::ServiceWorker)
        record->client->async_elaris_extension_end_context(id);
    auto pending = m_pending_host_requests.take(id);
    if (pending.has_value() && m_hooks.release_hold) {
        for (auto const& entry : *pending) {
            if (entry.value.worker_hold.has_value())
                m_hooks.release_hold(entry.value.extension, *entry.value.worker_hold);
        }
    }
    // The context is dropped first, so nothing is delivered to it while its ports close.
    m_contexts.remove(id);
    for (auto port : ports) {
        auto key = m_ports.get({id, port});
        if (!key.has_value())
            continue;
        auto found = m_channels.get(*key);
        if (!found.has_value())
            continue;
        end_closed(**found, id, port, DisconnectReason::NoResponse);
    }
}

// Content scripts are not in the list: they are not contexts of the extension's own pages, as Chrome has it.
String MessageRouter::contexts_json(Connection const& from, u64 context_id, String const& filter) const {
    auto asker = m_contexts.get(context_id);
    if (!asker.has_value() || !speaks_for(from, **asker) || (*asker)->kind == ContextKind::ContentScript)
        return {};
    // The filter is a renderer's text: checked for shape and depth before anything parses it.
    JsonObject options;
    if (filter.bytes().size() > 64 * 1024 || !is_valid_json(filter, 16))
        return {};
    if (auto parsed = JsonValue::from_string(filter); !parsed.is_error() && parsed.value().is_object())
        options = parsed.value().as_object();

    auto contains = [](JsonObject const& object, StringView key, Function<bool(JsonValue const&)> matches) {
        auto list = object.get_array(key);
        if (!list.has_value() || list->is_empty())
            return true;
        bool found = false;
        list->for_each([&](JsonValue const& value) { found |= matches(value); });
        return found;
    };

    JsonArray result;
    for (auto const& entry : m_contexts) {
        auto const& record = *entry.value;
        if (record.extension != (*asker)->extension || record.kind == ContextKind::ContentScript)
            continue;
        auto type = record.kind == ContextKind::ServiceWorker ? "BACKGROUND"sv : "TAB"sv;
        auto context_id_text = MUST(String::formatted("{:016x}", record.id));
        auto document_id = record.document.has_value() ? hex_id(*record.document) : String{};
        auto origin = record.kind == ContextKind::ServiceWorker
                          ? MUST(String::formatted("chrome-extension://{}", record.extension))
                          : record.url.origin().serialize();
        if (!contains(options, "contextTypes"sv,
                      [&](JsonValue const& v) { return v.is_string() && v.as_string() == type; }) ||
            !contains(options, "contextIds"sv,
                      [&](JsonValue const& v) { return v.is_string() && v.as_string() == context_id_text; }) ||
            !contains(options, "documentIds"sv,
                      [&](JsonValue const& v) { return v.is_string() && v.as_string() == document_id; }) ||
            !contains(options, "frameIds"sv,
                      [&](JsonValue const& v) {
                          return v.is_integer<i64>() && v.as_integer<i64>() == static_cast<i64>(record.frame_id);
                      }) ||
            !contains(options, "documentOrigins"sv,
                      [&](JsonValue const& v) { return v.is_string() && v.as_string() == origin; }))
            continue;
        if (auto incognito = options.get_bool("incognito"sv); incognito.has_value() && *incognito != record.is_private)
            continue;
        JsonObject object;
        object.set("contextType"sv, type);
        object.set("contextId"sv, context_id_text);
        // Elaris has no tab or window ids yet, so the extension sees Chrome's "none" for both.
        object.set("tabId"sv, -1);
        object.set("windowId"sv, -1);
        if (record.document.has_value())
            object.set("documentId"sv, document_id);
        object.set("frameId"sv, record.kind == ContextKind::ServiceWorker ? -1 : static_cast<i64>(record.frame_id));
        object.set("documentUrl"sv, record.kind == ContextKind::ServiceWorker
                                        ? String{}
                                        : record.url.serialize(URL::ExcludeFragment::No));
        object.set("documentOrigin"sv, origin);
        object.set("incognito"sv, record.is_private);
        result.must_append(move(object));
    }
    return result.serialized();
}

void MessageRouter::request_reload(Connection const& from, u64 context_id) {
    auto* speaker = find(context_id);
    if (!speaker || !speaks_for(from, *speaker) || speaker->kind == ContextKind::ContentScript)
        return;
    if (m_hooks.reload)
        m_hooks.reload(speaker->extension);
}

void MessageRouter::document_ended(Web::HTML::CrossProcessId document) {
    Vector<u64> ended;
    for (auto const& entry : m_contexts) {
        if (entry.value->document == document)
            ended.append(entry.key);
    }
    for (auto id : ended)
        remove_context(id);
}

void MessageRouter::process_ended(WebView::WebContentClient const& client) {
    Vector<u64> ended;
    for (auto const& entry : m_contexts) {
        if (entry.value->client.ptr() == &client)
            ended.append(entry.key);
    }
    for (auto id : ended)
        remove_context(id);
}

void MessageRouter::worker_ended(Web::HTML::WorkerAgentId agent, String const& extension) {
    Vector<u64> ended;
    for (auto const& entry : m_contexts) {
        if (entry.value->worker == agent)
            ended.append(entry.key);
    }
    for (auto id : ended)
        remove_context(id);
    // Whatever waited for a worker that is gone and has none coming is told nothing is there.
    wake_failed(extension);
}

void MessageRouter::wake_failed(String const& extension) {
    // Changes a worker that never came up was to hear of are not kept for one that might later.
    m_pending_storage_events.remove(extension);
    auto waiting = m_waiting.get(extension);
    if (!waiting.has_value())
        return;
    auto ids = move(*waiting);
    m_waiting.remove(extension);
    for (auto channel_id : ids) {
        if (auto channel = m_channels.get(channel_id); channel.has_value())
            finish(**channel, DisconnectReason::NoReceiver);
    }
}

void MessageRouter::extension_ended(String const& extension) {
    Vector<u64> ended;
    for (auto const& entry : m_contexts) {
        if (entry.value->extension == extension)
            ended.append(entry.key);
    }
    for (auto id : ended)
        remove_context(id);
    wake_failed(extension);
    m_pending_storage_events.remove(extension);
    m_storage_listening.remove(extension);
}

void MessageRouter::reset() {
    Vector<u64> all;
    for (auto const& entry : m_contexts)
        all.append(entry.key);
    for (auto id : all)
        remove_context(id);
    m_channels.clear();
    m_ports.clear();
    m_waiting.clear();
    m_pending_storage_events.clear();
    m_storage_listening.clear();
}

} // namespace Elaris::Extensions
