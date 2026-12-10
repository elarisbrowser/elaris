#pragma once

#include <AK/Function.h>
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/Optional.h>
#include <AK/RefPtr.h>
#include <AK/String.h>
#include <AK/Time.h>
#include <AK/Traits.h>
#include <AK/Types.h>
#include <AK/Vector.h>
#include <AK/WeakPtr.h>
#include <AK/kmalloc.h>

#include <LibURL/URL.h>
#include <LibWebCommon/HTML/CrossProcessId.h>
#include <LibWebCommon/HTML/WorkerAgentForward.h>
#include <LibWebCommon/Page/PageId.h>
#include <LibWebView/Forward.h>

#include "extension_kinds.h"

// The router is built into LibWebView, whose symbols are hidden unless exported; the bridge installs its hooks.
#define ELARIS_ROUTER_API __attribute__((visibility("default")))

namespace Elaris::Extensions {

// What the browser process knows about an extension, asked for when a context opens. Nothing a renderer says adds to
// it.
struct ExtensionInfo {
    u64 generation{0};
    // The manifest as JSON, for runtime.getManifest().
    String manifest;
    // Whether the extension may run in private windows.
    bool allowed_in_private{false};
    // What a context is opened with besides the manifest, as a JSON object: {"apis": [names], "environment":
    // {...}|null}. `apis` are the API permissions the user granted that Elaris implements; a context has the `chrome`
    // namespace of one of these only if it is listed. `environment` is what the context needs to answer
    // `runtime.getURL` and `chrome.i18n` without asking the browser (see `elaris_ladybird_extension_set_environment`).
    // The pieces are kept below and this is composed from them, so it is never edited by hand.
    String apis{R"({"apis":[],"environment":null})"_string};
    String granted_apis{"[]"_string};
    String environment{"null"_string};
};

// What the router asks of the rest of the browser. Installed by the bridge; with none installed no context opens.
struct RouterHooks {
    // The enabled extension with this ID. None for one that is unknown, disabled or removed.
    Function<Optional<ExtensionInfo>(String const& extension)> info;
    // The agent and generation of the extension's current background worker, if it has one registered (running or not).
    Function<Optional<Web::HTML::WorkerAgentId>(String const& extension, u64& generation)> current_worker;
    // Starts the extension's worker if it is registered and has no process; false if there is none to start.
    Function<bool(String const& extension)> wake_worker;
    // Holds a running or starting worker open while the browser does work for it. See BackgroundWorkers::acquire_hold.
    Function<Optional<u64>(String const& extension)> acquire_hold;
    Function<void(String const& extension, u64 hold)> release_hold;
    // The extension asked to be reloaded (runtime.reload). The browser decides whether and how; nothing runs in this
    // call.
    Function<void(String const& extension)> reload;
    // Answers one chrome.storage call of the extension, as the JSON the store sends back. The store is the browser's
    // own, outside the engine; the router only says who is asking and what it wants.
    Function<String(String const& extension, String const& request)> storage;
};

// Limits on what one context or one extension can make the browser process hold. Each is a bound, and a request over
// one is refused, never queued without end.
struct RouterLimits {
    // A message's JSON text. Chrome's own limit is 64 MiB.
    size_t max_message_bytes{64 * 1024 * 1024};
    // How deeply a message's JSON may nest. Checked before anything parses it, so a hostile renderer cannot take the
    // browser's stack.
    size_t max_json_depth{256};
    size_t max_port_name_bytes{4096};
    // The text of an error a receiver closes with, as far as it is passed on.
    size_t max_error_bytes{4096};
    // Open ports and pending requests of one context, counting both its senders' and its receivers' ends.
    size_t max_ports_per_context{1024};
    // Channels waiting for a sleeping worker to start, across the extension.
    size_t max_pending_wakes{256};
    // Contexts one extension can have open at a time.
    size_t max_contexts_per_extension{1024};
    // A storage call's JSON. Larger than any `set` that fits the 10 MiB quota, and no more.
    size_t max_storage_request_bytes{16 * 1024 * 1024};
};

// Routes the messages of extension contexts, and is the only thing that does. Every context has an id that the browser
// process made, from its own records, and that no process ever chooses; every port end belongs to one context; every
// message from a renderer names the context and the port it speaks for, and is refused unless the connection it arrived
// on is the one the context was made for. Ids are never reused, so a name that outlives its context reaches nothing.
class ELARIS_ROUTER_API MessageRouter {
  public:
    static MessageRouter& the();

    void set_hooks(RouterHooks);
    RouterHooks const& hooks() const {
        return m_hooks;
    }
    void set_limits(RouterLimits limits) {
        m_limits = limits;
    }
    RouterLimits const& limits() const {
        return m_limits;
    }

    // Who is speaking. A message arrives on one connection, and that is the only identity the router believes.
    struct Connection {
        WebView::WebContentClient const* page{nullptr};
        Optional<Web::HTML::WorkerAgentId> worker;
    };

    // What a context is, as the browser process knows it. Made by the `open_*` and `register_*` calls below.
    struct ContextRecord {
        AK_ALLOC_WITH_KMALLOC;
        u64 id{0};
        ContextKind kind{ContextKind::ContentScript};
        String extension;
        u64 generation{0};
        WeakPtr<WebView::WebContentClient> client;
        Optional<Web::HTML::WorkerAgentId> worker;
        // The document the context belongs to; none for a worker.
        Optional<Web::HTML::CrossProcessId> document;
        URL::URL url;
        bool is_private{false};
        // The numbers the extension sees as its frame and document.
        u64 frame_id{0};
        // The private session the context lives in, or none for the normal one. Contexts of two private sessions never
        // reach each other.
        Optional<u64> private_session;
        // The newest id of a port this context opened. Its next must be greater, so an id is never used twice.
        u64 last_port{0};
    };

    // An extension page asks for its context. Opens one only if the environment it names is a document this connection
    // hosts, of this extension's own origin, in a process pinned to the extension, and the extension is enabled (and
    // allowed in private windows if the document is private). Returns the context made, or none.
    Optional<ContextRecord const&> open_page_context(WebView::WebContentClient&, Web::PageId,
                                                     Web::HTML::EnvironmentId const&);
    // A worker asks for its context, as the worker the browser process started for the extension. Opens one only for
    // the agent that is the extension's current worker.
    Optional<ContextRecord const&> open_worker_context(Web::HTML::WorkerAgentId, WebView::WebContentClient& process);
    // The browser process runs content scripts of `extension` in `document` of `client`'s page. Returns the context
    // they speak as: the same one while the document stays, so every run in it shares one.
    Optional<ContextRecord const&> register_content_context(WebView::WebContentClient&, Web::PageId,
                                                            Web::HTML::CrossProcessId document,
                                                            URL::URL const& document_url, bool is_private,
                                                            String const& extension, u64 generation);

    // Messages from a renderer. Each is dropped unless it holds, with no answer: a renderer is not told why, which
    // would tell it which ids exist. `target` is the extension the sender asked to reach, empty for its own. Only its
    // own is ever routed to.
    void open_channel(Connection const&, u64 context, u64 port, String target, String name, bool is_one_shot,
                      String message);
    void post_message(Connection const&, u64 context, u64 port, String message);
    void close_port(Connection const&, u64 context, u64 port, u8 reason, String error);
    void close_context_from(Connection const&, u64 context);
    // The open contexts of the asking context's own extension that match `filter` (the options of runtime.getContexts,
    // as JSON), as the JSON array runtime.getContexts returns. Empty text if the asker is not a context of this
    // connection.
    String contexts_json(Connection const&, u64 context, String const& filter) const;
    void request_reload(Connection const&, u64 context);
    // A chrome.storage call. The caller's kind decides whether it may reach the areas that are closed to content
    // scripts; nothing the request says about who is calling is believed. The answer, and the changes it made, go to
    // the caller in one message, and the changes alone go to the extension's other contexts.
    void storage_request(Connection const&, u64 context, u64 request, String request_json);
    // Completes a host request which deliberately waited for a browser UI action, such as opening an action popup.
    bool complete_host_request(u64 context, u64 request, String const& response);

    // Things the browser process learns itself, which end contexts. Each fires `onDisconnect` on the other end of every
    // port and fails every request still waiting, and releases the worker's holds.
    void document_ended(Web::HTML::CrossProcessId document);
    void process_ended(WebView::WebContentClient const&);
    // `extension` is whose worker it was, so a request that waited for a worker that never came up is failed.
    void worker_ended(Web::HTML::WorkerAgentId, String const& extension);
    void extension_ended(String const& extension);
    // A worker that was asked for could not be started: whatever waited for it is told nothing is there.
    void wake_failed(String const& extension);

    size_t context_count() const {
        return m_contexts.size();
    }
    size_t context_count(String const& extension) const;
    size_t channel_count() const {
        return m_channels.size();
    }
    Optional<ContextRecord const&> context(u64 id) const;
    bool has_port(u64 context, u64 port) const;
    // Checks `text` is one JSON value nested no deeper than `max_depth`, without building it.
    static bool is_valid_json(StringView text, size_t max_depth);

    // Ends everything, as the browser does at shutdown.
    void reset();

  private:
    struct End {
        u64 context{0};
        u64 port{0};
        bool open{true};
    };
    struct Channel {
        AK_ALLOC_WITH_KMALLOC;
        u64 id{0};
        String extension;
        String name;
        bool is_one_shot{false};
        bool responded{false};
        End sender;
        Vector<End> receivers;
        // Whether any receiver that closed without answering had a listener, which changes what the sender is told.
        bool a_receiver_listened{false};
        // A hold on the extension's worker, while the worker is a receiver and the request is waiting.
        Optional<u64> hold;
        // Set while waiting for a sleeping worker to start.
        bool waiting_for_worker{false};
        // The message and sender to deliver once the worker's context opens.
        String first_message;
        // What the sender posted on a connection before the worker was there to take it, in order.
        Vector<String> queued_messages;
        size_t queued_bytes{0};
    };

    struct PendingHostRequest {
        String extension;
        u64 generation{0};
        Optional<u64> worker_hold;
    };

    struct PortKey {
        u64 context{0};
        u64 port{0};
        bool operator==(PortKey const&) const = default;
    };
    struct PortKeyTraits : public Traits<PortKey> {
        static unsigned hash(PortKey const& key) {
            return pair_int_hash(u64_hash(key.context), u64_hash(key.port));
        }
    };

    ContextRecord* find(u64 context);
    bool speaks_for(Connection const&, ContextRecord const&) const;
    void add_context(NonnullOwnPtr<ContextRecord>);
    bool eligible_receiver(ContextRecord const& from, ContextRecord const& to) const;
    String sender_json(ContextRecord const&) const;
    void deliver_channel(ContextRecord& to, u64 port, Channel const&, String const& message, String const& sender);
    void note_worker_activity(ContextRecord const&);
    void deliver_storage_response(ContextRecord& to, u64 request, String const& response);
    void deliver_storage_changed(ContextRecord& to, String const& area, String const& changes);
    void flush_storage_events(ContextRecord& worker);
    void deliver_message(ContextRecord& to, u64 port, String const& message);
    void disconnect(ContextRecord& to, u64 port, DisconnectReason, String const& error = {});
    // Ends one end of a channel; the other ends are told as the rules of the kind of channel say.
    void end_closed(Channel&, u64 context, u64 port, DisconnectReason reported, String error = {});
    void finish(Channel&, DisconnectReason toward_sender, String const& error = {});
    void release_hold(Channel&);
    void remove_context(u64 id);
    void flush_waiting(ContextRecord& worker);
    bool within_limits(ContextRecord const&, size_t new_ports) const;
    u64 ports_of(u64 context) const;

    RouterHooks m_hooks;
    RouterLimits m_limits;
    HashMap<u64, NonnullOwnPtr<ContextRecord>> m_contexts;
    HashMap<u64, NonnullOwnPtr<Channel>> m_channels;
    // Browser UI operations complete extension API promises only after they actually finish.
    HashMap<u64, HashMap<u64, PendingHostRequest>> m_pending_host_requests;
    // The channel each port end belongs to. Every end of every channel is in here, and nowhere else is an end found.
    HashMap<PortKey, u64, PortKeyTraits> m_ports;
    // Channels waiting for an extension's sleeping worker to start, in order.
    HashMap<String, Vector<u64>> m_waiting;
    // A change to `chrome.storage` that a sleeping worker has yet to hear of.
    // Merged per key, so what it holds is bounded by the store, not by how many writes a sleeping worker missed.
    HashMap<String, HashMap<String, JsonObject>> m_pending_storage_events;
    // The extensions whose worker registered a `storage.onChanged` listener, which a change wakes it for. Kept until
    // the extension ends, as Chromium keeps a worker's registrations.
    HashTable<String> m_storage_listening;
    u64 m_next_context{0};
    u64 m_next_channel{0};
    // Receiver port ids are chosen here with the top bit set; a context chooses its own ports' ids below it, so the two
    // never meet.
    u64 m_next_receiver_port{0};
};

} // namespace Elaris::Extensions
