#include <AK/Debug.h>

#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/LocalNavigable.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/Page/Page.h>

#include <WebContent/ConnectionFromClient.h>
#include <WebContent/PageClient.h>
#include <WebContent/Worker/ConnectionFromClient.h>
#include <WebContent/Worker/WorkerHost.h>

#include "chrome_api.h"
#include "extension_support.h"
#include "extension_worlds.h"
#include "window_hook.h"

// The renderer's half of extension messaging, for the two kinds of thread that can host a context: a page's process,
// which speaks to the browser over the page connection, and the extension's worker, which speaks over its own. Both are
// told what to deliver by the browser process, and ask it for everything else.

namespace Elaris::Extensions {

namespace {

// The renderer holds one page connection, so one transport serves every page context in it.
WebContent::ConnectionFromClient* g_page_connection = nullptr;
ContextTransport& page_transport_storage() {
    static auto& transport = *new ContextTransport;
    return transport;
}
WebWorker::ConnectionFromClient* g_worker_connection = nullptr;
ContextTransport& worker_transport_storage() {
    static auto& transport = *new ContextTransport;
    return transport;
}

Optional<ContextOpening> open_page_context(Web::Page& page, Web::HTML::EnvironmentId const& environment_id) {
    if (!g_page_connection)
        return {};
    auto response =
        g_page_connection->send_sync_but_allow_failure<Messages::WebContentClient::ElarisOpenExtensionContext>(
            page.client().id(), environment_id);
    if (!response || response->context_id() == 0)
        return {};
    return ContextOpening{response->context_id(), response->generation(), response->extension(), response->manifest(),
                          response->apis()};
}

// A document of an extension asks for its context as it is set up. The browser process says whether it is one.
void page_window_hook(Web::Page& page, JS::Realm& realm, Web::HTML::EnvironmentId const& environment_id,
                      URL::URL const&) {
    if (auto opening = open_page_context(page, environment_id); opening.has_value())
        install_chrome(realm, ContextKind::ExtensionPage, opening.release_value(), &page_transport_storage());
}

} // namespace

ContextTransport* page_transport() {
    return &page_transport_storage();
}

void set_up_page_extension_support(WebContent::ConnectionFromClient& connection) {
    g_page_connection = &connection;
    auto* page = &connection;
    page_transport_storage().open_channel = [page](u64 context, u64 port, String const& target, String const& name,
                                                   bool is_one_shot, String const& message) {
        page->async_elaris_extension_open_channel(context, port, target, name, is_one_shot, message);
    };
    page_transport_storage().post_message = [page](u64 context, u64 port, String const& message) {
        page->async_elaris_extension_post_message(context, port, message);
    };
    page_transport_storage().close_port = [page](u64 context, u64 port, DisconnectReason reason, String const& error) {
        page->async_elaris_extension_close_port(context, port, static_cast<u8>(reason), error);
    };
    page_transport_storage().context_closed = [page](u64 context) {
        page->async_elaris_extension_context_closed(context);
    };
    page_transport_storage().list_contexts = [page](u64 context, String const& filter) -> String {
        auto response =
            page->send_sync_but_allow_failure<Messages::WebContentClient::ElarisExtensionListContexts>(context, filter);
        return response ? response->contexts() : String{};
    };
    page_transport_storage().request_reload = [page](u64 context) {
        page->async_elaris_extension_request_reload(context);
    };
    page_transport_storage().storage_request = [page](u64 context, u64 request, String const& json) {
        page->async_elaris_extension_storage_request(context, request, json);
    };
    set_window_realm_hook(page_window_hook);
}

void set_up_worker_extension_support(WebWorker::ConnectionFromClient& connection) {
    g_worker_connection = &connection;
    auto* worker = &connection;
    worker_transport_storage().open_channel = [worker](u64 context, u64 port, String const& target, String const& name,
                                                       bool is_one_shot, String const& message) {
        worker->async_elaris_extension_open_channel(context, port, target, name, is_one_shot, message);
    };
    worker_transport_storage().post_message = [worker](u64 context, u64 port, String const& message) {
        worker->async_elaris_extension_post_message(context, port, message);
    };
    worker_transport_storage().close_port = [worker](u64 context, u64 port, DisconnectReason reason,
                                                     String const& error) {
        worker->async_elaris_extension_close_port(context, port, static_cast<u8>(reason), error);
    };
    worker_transport_storage().context_closed = [worker](u64 context) {
        worker->async_elaris_extension_context_closed(context);
    };
    worker_transport_storage().list_contexts = [worker](u64 context, String const& filter) -> String {
        auto response = worker->send_sync_but_allow_failure<Messages::WebWorkerClient::ElarisExtensionListContexts>(
            context, filter);
        return response ? response->contexts() : String{};
    };
    worker_transport_storage().request_reload = [worker](u64 context) {
        worker->async_elaris_extension_request_reload(context);
    };
    worker_transport_storage().storage_request = [worker](u64 context, u64 request, String const& json) {
        worker->async_elaris_extension_storage_request(context, request, json);
    };
}

// The worker's global scope has its realm and interfaces and no script has run. If the browser process made this
// worker's context, the realm gets its `chrome` before the script, so the script's listeners and calls find it.
void did_set_up_service_worker_realm(JS::Realm& realm) {
    if (!g_worker_connection)
        return;
    auto response =
        g_worker_connection->send_sync_but_allow_failure<Messages::WebWorkerClient::ElarisOpenExtensionContext>();
    if (!response || response->context_id() == 0)
        return;
    install_chrome(realm, ContextKind::ServiceWorker,
                   ContextOpening{response->context_id(), response->generation(), response->extension(),
                                  response->manifest(), response->apis()},
                   &worker_transport_storage());
}

} // namespace Elaris::Extensions

namespace WebContent {

void ConnectionFromClient::elaris_extension_deliver_channel(u64 context_id, u64 port_id, String name, bool is_one_shot,
                                                            String message, String sender) {
    Elaris::Extensions::deliver_channel(context_id, port_id, name, is_one_shot, message, sender);
}

void ConnectionFromClient::elaris_extension_deliver_message(u64 context_id, u64 port_id, String message) {
    Elaris::Extensions::deliver_message(context_id, port_id, message);
}

void ConnectionFromClient::elaris_extension_disconnect_port(u64 context_id, u64 port_id, u8 reason, String error) {
    if (reason > static_cast<u8>(Elaris::Extensions::DisconnectReason::Error))
        reason = 0;
    Elaris::Extensions::disconnect_port(context_id, port_id, static_cast<Elaris::Extensions::DisconnectReason>(reason),
                                        error);
}

void ConnectionFromClient::elaris_extension_end_context(u64 context_id) {
    Elaris::Extensions::end_context(context_id);
}

void ConnectionFromClient::elaris_extension_storage_response(u64 context_id, u64 request_id, String response) {
    Elaris::Extensions::deliver_storage_response(context_id, request_id, response);
}

void ConnectionFromClient::elaris_extension_storage_changed(u64 context_id, String area, String changes) {
    Elaris::Extensions::deliver_storage_changed(context_id, area, changes);
}

// Test-only: the messages a hostile renderer would send, with ids it was not given. The browser process must refuse
// every one; none of them waits for an answer, and a test looks at what the browser did.
//
//   open_channel          a request on `context_id` with port id `port_id`, carrying `text`
//   open_channel_foreign  the same, naming the extension in `text` as the target
//   post_message          `text` on a port
//   close_port            closes a port
//   context_closed        says a context is closed
//   open_context          asks for the context of this page's active document, as a website's would
//   storage_request      a chrome.storage call, `text` being its JSON, on request id `port_id`
//   diagnostics           reports the contexts this process holds
void ConnectionFromClient::elaris_probe_extension_messaging(u64 probe_id, String action, u64 context_id, u64 port_id,
                                                            String text) {
    auto report = [this, probe_id](String text) { async_elaris_extension_probe_result(probe_id, move(text), {}); };
    if (action == "open_channel"sv) {
        async_elaris_extension_open_channel(context_id, port_id, {}, {}, true, text);
    } else if (action == "open_channel_foreign"sv) {
        async_elaris_extension_open_channel(context_id, port_id, text, {}, true, "null"_string);
    } else if (action == "post_message"sv) {
        async_elaris_extension_post_message(context_id, port_id, text);
    } else if (action == "close_port"sv) {
        async_elaris_extension_close_port(context_id, port_id, 0, String{});
    } else if (action == "context_closed"sv) {
        async_elaris_extension_context_closed(context_id);
    } else if (action == "open_context"sv) {
        // The page's own first page and the environment of its active document: a website has no extension context.
        auto page = this->page(Web::PageId{static_cast<u64>(port_id)});
        if (!page.has_value() || !page->page().has_local_traversable())
            return report("no page"_string);
        auto document = page->page().local_traversable()->active_document();
        if (!document)
            return report("no document"_string);
        auto response = send_sync_but_allow_failure<Messages::WebContentClient::ElarisOpenExtensionContext>(
            Web::PageId{static_cast<u64>(port_id)}, document->relevant_settings_object().id);
        return report(response ? MUST(String::formatted("context {}", response->context_id())) : "no answer"_string);
    } else if (action == "list_contexts"sv) {
        auto response =
            send_sync_but_allow_failure<Messages::WebContentClient::ElarisExtensionListContexts>(context_id, text);
        return report(response && !response->contexts().is_empty() ? response->contexts() : "(refused)"_string);
    } else if (action == "request_reload"sv) {
        async_elaris_extension_request_reload(context_id);
    } else if (action == "storage_request"sv) {
        async_elaris_extension_storage_request(context_id, port_id, text);
    } else if (action == "diagnostics"sv) {
        return report(Elaris::Extensions::context_diagnostics());
    }
    report("sent"_string);
}

} // namespace WebContent

namespace WebWorker {

void ConnectionFromClient::elaris_extension_deliver_channel(u64 context_id, u64 port_id, String name, bool is_one_shot,
                                                            String message, String sender) {
    run_extension_work(
        [=] { Elaris::Extensions::deliver_channel(context_id, port_id, name, is_one_shot, message, sender); });
}

void ConnectionFromClient::elaris_extension_deliver_message(u64 context_id, u64 port_id, String message) {
    run_extension_work([=] { Elaris::Extensions::deliver_message(context_id, port_id, message); });
}

void ConnectionFromClient::elaris_extension_disconnect_port(u64 context_id, u64 port_id, u8 reason, String error) {
    if (reason > static_cast<u8>(Elaris::Extensions::DisconnectReason::Error))
        reason = 0;
    run_extension_work([=] {
        Elaris::Extensions::disconnect_port(context_id, port_id,
                                            static_cast<Elaris::Extensions::DisconnectReason>(reason), error);
    });
}

void ConnectionFromClient::elaris_extension_storage_response(u64 context_id, u64 request_id, String response) {
    run_extension_work([=] { Elaris::Extensions::deliver_storage_response(context_id, request_id, response); });
}

// Changes that arrive before the worker's script has run wait for it. Their text is bounded: past it a change is not
// held, and a worker still loading its script reads the store, which is authoritative, rather than hear every change.
static constexpr size_t max_deferred_storage_bytes = 64 * 1024 * 1024;
static size_t s_deferred_storage_bytes = 0;

void ConnectionFromClient::elaris_extension_storage_changed(u64 context_id, String area, String changes) {
    bool const deferred = !m_worker_host || !m_worker_host->script_has_run();
    size_t const bytes = area.bytes().size() + changes.bytes().size();
    if (deferred) {
        if (s_deferred_storage_bytes + bytes > max_deferred_storage_bytes)
            return;
        s_deferred_storage_bytes += bytes;
    }
    run_extension_work([=] {
        if (deferred)
            s_deferred_storage_bytes -= bytes;
        Elaris::Extensions::deliver_storage_changed(context_id, area, changes);
    });
}

// Test-only, as for a page: the worker sends messages with ids it was not given.
void ConnectionFromClient::elaris_probe_extension_messaging(u64 probe_id, String action, u64 context_id, u64 port_id,
                                                            String text) {
    if (action == "open_channel"sv)
        async_elaris_extension_open_channel(context_id, port_id, {}, {}, true, text);
    else if (action == "post_message"sv)
        async_elaris_extension_post_message(context_id, port_id, text);
    else if (action == "close_port"sv)
        async_elaris_extension_close_port(context_id, port_id, 0, String{});
    else if (action == "context_closed"sv)
        async_elaris_extension_context_closed(context_id);
    else if (action == "storage_request"sv)
        async_elaris_extension_storage_request(context_id, port_id, text);
    else if (action == "diagnostics"sv)
        return async_elaris_extension_probe_result(probe_id, Elaris::Extensions::context_diagnostics());
    else
        return async_elaris_extension_probe_result(probe_id, "unsupported"_string);
    async_elaris_extension_probe_result(probe_id, "sent"_string);
}

} // namespace WebWorker
