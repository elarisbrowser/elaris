#pragma once

#include <AK/Function.h>
#include <AK/String.h>
#include <AK/Types.h>

#include <LibJS/Forward.h>

#include "extension_kinds.h"

namespace Elaris::Extensions {

// How a context reaches the browser process. Each renderer thread that can host a context has one: a page's connection,
// or the worker's own.
struct ContextTransport {
    // `target` is the extension the call asked to reach; empty for the context's own.
    Function<void(u64 context, u64 port, String const& target, String const& name, bool is_one_shot,
                  String const& message)>
        open_channel;
    Function<void(u64 context, u64 port, String const& message)> post_message;
    Function<void(u64 context, u64 port, DisconnectReason, String const& error)> close_port;
    Function<void(u64 context)> context_closed;
    // Asks the browser process for the open contexts of the extension that match a filter; empty text if it refuses.
    Function<String(u64 context, String const& filter)> list_contexts;
    Function<void(u64 context)> request_reload;
    // One chrome.storage call, as JSON, answered later by `deliver_storage_response` with the same request id. Request
    // id 0 is for a message that has no answer.
    Function<void(u64 context, u64 request, String const& json)> storage_request;
};

// What the browser process answered when a context asked to open. `context_id` 0 is a refusal.
struct ContextOpening {
    u64 context_id{0};
    u64 generation{0};
    String extension;
    String manifest;
    // The API permissions the user granted that Elaris implements, as a JSON array of names.
    String apis;
};

// The events the browser process can fire in a context's `chrome.runtime`, beside its messages.
enum class RuntimeEvent : u8 {
    Installed,
    Startup,
    ActionClicked,
    TabsActivated,
    TabsUpdated,
    TabsRemoved,
    WindowsFocusChanged,
};

// Gives the realm the `chrome` object of an extension context. Only the browser process makes a context, so this is
// called only with one it made; a realm of any other kind never gets the object, and so an ordinary website has no way
// to see or reach any of it. The object has what Chrome gives a context of this kind and nothing it does not: every
// other API stays `undefined`.
void install_chrome(JS::Realm&, ContextKind, ContextOpening, ContextTransport*);

// What the browser process tells a context. Each names the context, and is ignored if this process holds none by it.
void deliver_channel(u64 context, u64 port, String const& name, bool is_one_shot, String const& message,
                     String const& sender);
void deliver_message(u64 context, u64 port, String const& message);
void disconnect_port(u64 context, u64 port, DisconnectReason, String const& error);
void end_context(u64 context);
// Drops every context of this process, and with them every root they hold, before the heap they point into is
// destroyed.
void end_all_contexts();
// The browser process's answer to a storage call, and a change another context made to the extension's storage. Each
// names the context and is ignored if this process holds none by it.
void deliver_storage_response(u64 context, u64 request, String const& response);
void deliver_storage_changed(u64 context, String const& area, String const& changes);
// Fires `runtime.onInstalled` or `runtime.onStartup` in the context; `payload` is the JSON details for the former.
void dispatch_runtime_event(u64 context, RuntimeEvent, String const& payload);
// The id of the context that is the worker's own, or 0 before it has one.
u64 worker_context_id();

// Test-only. Reports what the extension state of this process is, as JSON.
String context_diagnostics();

} // namespace Elaris::Extensions
