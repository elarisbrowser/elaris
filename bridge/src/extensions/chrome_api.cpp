#include "chrome_api.h"

#include <AK/HashMap.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/ScopeGuard.h>
#include <AK/StringBuilder.h>
#include <AK/Vector.h>

#include <LibGC/Heap.h>
#include <LibGC/Root.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/JSONObject.h>
#include <LibJS/Runtime/NativeFunction.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Promise.h>
#include <LibJS/Runtime/PromiseCapability.h>
#include <LibJS/Runtime/PromiseConstructor.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibWeb/HTML/Scripting/TemporaryExecutionContext.h>

// What an extension context sees as `chrome.runtime`. Each piece is a native function of the context's own realm, so
// the objects, promises, errors and callbacks it makes belong to that realm and to nothing else. Chrome's own behaviour
// is the reference: argument forms and errors follow extensions/renderer/api/messaging, and the places where this does
// not are listed in docs/extensions/runtime-api.md.

namespace Elaris::Extensions {

namespace {

constexpr StringView receiving_end_missing = "Could not establish connection. Receiving end does not exist."sv;
constexpr StringView closed_before_response = "The message port closed before a response was received."sv;
constexpr StringView could_not_serialize = "Could not serialize message."sv;
constexpr StringView send_message_signature =
    "runtime.sendMessage(optional string extensionId, any message, optional object options, optional function callback)"sv;
// Chrome's own limit on one message.
constexpr size_t max_message_bytes = 64 * 1024 * 1024;

enum class ListenerKind : u8 {
    RuntimeOnMessage,
    RuntimeOnConnect,
    RuntimeOnInstalled,
    RuntimeOnStartup,
    ActionOnClicked,
    TabsOnActivated,
    TabsOnUpdated,
    TabsOnRemoved,
    WindowsOnFocusChanged,
    PortOnMessage,
    PortOnDisconnect,
    StorageOnChanged,
    LocalOnChanged,
    SessionOnChanged,
};

constexpr size_t storage_event_count = 3;
// What an area of `chrome.storage` holds as a quota. The browser process's store enforces its own, which is the same.
constexpr u64 storage_quota_bytes = 10 * 1024 * 1024;
// Chrome's value converter stops this deep: an object nested this far down is stored empty.
constexpr size_t max_storage_depth = 100;
// Values one `set` may walk: more than the 10 MiB quota could hold (a value takes two bytes at the least), and far
// fewer than a shared graph can name.
constexpr size_t max_storage_values = 8 * 1024 * 1024;
constexpr StringView storage_too_large = "Value is too large to store"sv;
constexpr StringView storage_not_serializable = "Cannot serialize value to JSON"sv;

using Listeners = Vector<GC::Root<JS::Object>>;

// One end of a channel as this context holds it.
struct Port {
    AK_ALLOC_WITH_KMALLOC;
    u64 id{0};
    bool is_sender{false};
    bool is_one_shot{false};
    // Sender of a one-off request: how the answer reaches the caller. A callback, or a promise's two functions.
    GC::Root<JS::Object> callback;
    GC::Root<JS::Object> resolve;
    GC::Root<JS::Object> reject;
    // A port made by connect() or received through onConnect.
    Listeners on_message;
    Listeners on_disconnect;
    String name;
    // The object the extension holds for it, passed to its listeners.
    GC::Root<JS::Object> object;
};

// A chrome.storage call waiting for the browser process's answer.
struct StorageCall {
    AK_ALLOC_WITH_KMALLOC;
    GC::Root<JS::Object> callback;
    GC::Root<JS::Object> resolve;
    GC::Root<JS::Object> reject;
    // Whether the answer carries a value (a read does; a write does not).
    bool has_result{false};
};

// What a context answers `runtime.getURL` and `chrome.i18n` from, given by the browser process when the context opens
// (`elaris_ladybird_extension_set_environment`). Nothing in it grants anything: whether a URL is served is decided by
// the browser process.
struct Environment {
    // The host `use_dynamic_url` resources are named by, and the patterns of the resources named that way.
    String dynamic_host;
    Vector<String> dynamic_patterns;
    // Lowercase message name to its text, placeholders expanded and `@@` messages included.
    HashMap<String, String> messages;
    String ui_language;
    Vector<String> accept_languages;
};

struct Context {
    AK_ALLOC_WITH_KMALLOC;
    ContextKind kind{ContextKind::ContentScript};
    ContextOpening opening;
    Environment environment;
    ContextTransport* transport{nullptr};
    GC::Root<JS::Realm> realm;
    u64 next_port{0};
    HashMap<u64, NonnullOwnPtr<Port>> ports;
    Listeners runtime_listeners[9];
    Listeners storage_listeners[storage_event_count];
    HashMap<u64, NonnullOwnPtr<StorageCall>> storage_calls;
    u64 next_storage_call{0};
    // A worker tells the browser process once that it listens for changes, so a change while it sleeps wakes it.
    bool storage_listen_sent{false};
    // Set for the length of a callback, as `runtime.lastError`.
    GC::Root<JS::Object> last_error;
    bool has_last_error{false};
};

// A thread's own: the roots of a context belong to the heap of the thread it runs on, and a page's process also runs
// ordinary workers, which must neither see nor end its content-script contexts.
HashMap<u64, NonnullOwnPtr<Context>>& contexts() {
    thread_local auto& table = *new HashMap<u64, NonnullOwnPtr<Context>>;
    return table;
}

thread_local u64 g_worker_context = 0;

Context* find_context(u64 id) {
    auto found = contexts().get(id);
    return found.has_value() ? *found : nullptr;
}

Port* find_port(Context& context, u64 port) {
    auto found = context.ports.get(port);
    return found.has_value() ? *found : nullptr;
}

Listeners& listeners_of(Context& context, u64 port_id, ListenerKind kind) {
    switch (kind) {
    case ListenerKind::PortOnMessage:
        if (auto* port = find_port(context, port_id))
            return port->on_message;
        break;
    case ListenerKind::PortOnDisconnect:
        if (auto* port = find_port(context, port_id))
            return port->on_disconnect;
        break;
    case ListenerKind::StorageOnChanged:
    case ListenerKind::LocalOnChanged:
    case ListenerKind::SessionOnChanged:
        return context
            .storage_listeners[static_cast<size_t>(kind) - static_cast<size_t>(ListenerKind::StorageOnChanged)];
    default:
        return context.runtime_listeners[static_cast<size_t>(kind)];
    }
    static auto& empty = *new Listeners;
    empty.clear();
    return empty;
}

// What gives a native function its context and port, and what it does.
using Body = JS::ThrowCompletionOr<JS::Value> (*)(u64 context, u64 port, u8 tag, JS::VM&);

GC::Ref<GC::Function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>> closure(u64 context, u64 port, u8 tag, Body body) {
    return GC::create_function<JS::ThrowCompletionOr<JS::Value>(JS::VM&)>(
        GC::Heap::the(), GC::captures(context, port, tag, body),
        [](u64& context, u64& port, u8& tag, Body& body, JS::VM& vm) { return body(context, port, tag, vm); });
}

void define_function(JS::Realm& realm, JS::Object& target, StringView name, i32 length, u64 context, u64 port,
                     Body body, u8 tag = 0) {
    target.define_native_function(realm, Utf16FlyString::from_utf8(name), closure(context, port, tag, body), length,
                                  JS::default_attributes);
}

GC::Ref<JS::NativeFunction> make_function(JS::Realm& realm, StringView name, i32 length, u64 context, u64 port,
                                          Body body, u8 tag = 0) {
    return JS::NativeFunction::create(realm, closure(context, port, tag, body), length,
                                      Utf16FlyString::from_utf8(name));
}

JS::Value js_string(JS::VM& vm, StringView text) {
    return JS::PrimitiveString::create(vm, Utf16String::from_utf8(text));
}

// What Chrome says of an invalid call.
JS::Completion invalid_call(JS::VM& vm, ByteString const& signature, ByteString const& detail) {
    return vm.throw_completion<JS::TypeError>(
        Utf16String::formatted("Error in invocation of {}: {}", signature, detail));
}

StringView type_name(JS::Value value) {
    if (value.is_undefined())
        return "undefined"sv;
    if (value.is_null())
        return "null"sv;
    if (value.is_boolean())
        return "boolean"sv;
    if (value.is_number())
        return value.is_integral_number() ? "integer"sv : "number"sv;
    if (value.is_string())
        return "string"sv;
    if (value.is_function())
        return "function"sv;
    return "object"sv;
}

// JSON.stringify as Chrome applies it to a message: undefined is null. Anything that does not come out as a JSON text
// (a circular structure, a BigInt, a function, a symbol) could not be serialized: a live Chrome run gives the same
// "Could not serialize message." for a BigInt, a cycle and a function, not the engine's own error. `sendMessage`
// reports it against its signature (a TypeError); `port.postMessage` throws a plain Error.
JS::ThrowCompletionOr<String> serialize(JS::VM& vm, JS::Value value, StringView signature = {}) {
    if (value.is_undefined())
        value = JS::js_null();
    auto text = JS::JSONObject::stringify_impl(vm, value, JS::js_undefined(), JS::js_undefined());
    if (text.is_error() || !text.value().has_value()) {
        if (!signature.is_empty())
            return invalid_call(vm, signature, could_not_serialize);
        return vm.throw_completion<JS::Error>(Utf16String::from_utf8(could_not_serialize));
    }
    auto utf8 = text.value()->to_utf8();
    if (utf8.bytes().size() > max_message_bytes)
        return vm.throw_completion<JS::TypeError>(
            Utf16String::formatted("Message length exceeded maximum allowed length of {}.", max_message_bytes));
    return utf8;
}

JS::ThrowCompletionOr<JS::Value> deserialize(JS::VM& vm, String const& json) {
    auto text = Utf16String::from_utf8(json);
    return JS::JSONObject::parse_json(vm, text.utf16_view());
}

GC::Ref<JS::Object> plain_object(JS::Realm& realm) {
    return JS::Object::create(realm, realm.intrinsics().object_prototype());
}

void set_property(JS::Object& object, StringView key, JS::Value value) {
    MUST(object.create_data_property_or_throw(Utf16FlyString::from_utf8(key), value));
}

// Runs a callback with `runtime.lastError` set to `error` (or unset), as Chrome does: the property is only there for
// the length of the call.
void call_with_last_error(Context& context, JS::Object& callback, Optional<String> const& error,
                          ReadonlySpan<JS::Value> arguments) {
    auto& vm = JS::VM::the();
    auto& realm = *context.realm;
    Web::HTML::TemporaryExecutionContext execution_context(realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    if (error.has_value()) {
        auto object = plain_object(realm);
        set_property(*object, "message"sv, js_string(vm, *error));
        context.last_error = GC::make_root(object);
        context.has_last_error = true;
    }
    // An exception in the callback is the extension's own; there is nowhere to report it that is not a log of its data.
    (void)JS::call(vm, JS::Value(&callback), JS::js_undefined(), arguments);
    context.has_last_error = false;
    context.last_error = GC::Root<JS::Object>{};
}

void call_listeners(Context& context, Listeners const& registered, ReadonlySpan<JS::Value> arguments) {
    // A listener may disconnect the port or remove listeners, so the ones to call are fixed first.
    auto listeners = registered;
    auto& vm = JS::VM::the();
    Web::HTML::TemporaryExecutionContext execution_context(*context.realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    for (auto const& listener : listeners)
        (void)JS::call(vm, JS::Value(listener.ptr()), JS::js_undefined(), arguments);
}

Optional<String> error_message_of(JS::VM& vm, JS::Value value) {
    if (!value.is_object())
        return {};
    auto message = value.as_object().get("message"_utf16_fly_string);
    if (message.is_error() || !message.value().is_string())
        return {};
    auto text = message.value().to_utf16_string(vm);
    if (text.is_error())
        return {};
    return text.value().to_utf8();
}

String error_text(DisconnectReason reason, String const& error) {
    switch (reason) {
    case DisconnectReason::NoReceiver:
        return MUST(String::from_utf8(receiving_end_missing));
    case DisconnectReason::NoResponse:
        return MUST(String::from_utf8(closed_before_response));
    case DisconnectReason::Error:
        return error.is_empty() ? "The message sender reported an error."_string : error;
    case DisconnectReason::Closed:
        break;
    }
    return {};
}

// ---------------------------------------------------------------------------------------------------------------------
// Ports

JS::ThrowCompletionOr<JS::Value> port_post_message(u64 context_id, u64 port_id, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    auto* port = context ? find_port(*context, port_id) : nullptr;
    if (!port)
        return vm.throw_completion<JS::Error>(Utf16String::from_utf8("Attempting to use a disconnected port object"sv));
    auto json = TRY(serialize(vm, vm.argument(0)));
    context->transport->post_message(context_id, port_id, json);
    return JS::js_undefined();
}

JS::ThrowCompletionOr<JS::Value> port_disconnect(u64 context_id, u64 port_id, u8, JS::VM&) {
    auto* context = find_context(context_id);
    if (!context || !find_port(*context, port_id))
        return JS::js_undefined();
    context->ports.remove(port_id);
    context->transport->close_port(context_id, port_id, DisconnectReason::Closed, {});
    return JS::js_undefined();
}

JS::ThrowCompletionOr<JS::Value> add_listener(u64 context_id, u64 port_id, u8 tag, JS::VM& vm);
JS::ThrowCompletionOr<JS::Value> remove_listener(u64 context_id, u64 port_id, u8 tag, JS::VM& vm);
JS::ThrowCompletionOr<JS::Value> has_listener(u64 context_id, u64 port_id, u8 tag, JS::VM& vm);
JS::ThrowCompletionOr<JS::Value> has_listeners(u64 context_id, u64 port_id, u8 tag, JS::VM& vm);

// An event object, with Chrome's four methods. `signature_prefix` names it in errors, as in `runtime.onMessage`.
GC::Ref<JS::Object> make_event(JS::Realm& realm, u64 context, ListenerKind kind, u64 port) {
    auto event = plain_object(realm);
    auto tag = static_cast<u8>(kind);
    define_function(realm, *event, "addListener"sv, 1, context, port, add_listener, tag);
    define_function(realm, *event, "removeListener"sv, 1, context, port, remove_listener, tag);
    define_function(realm, *event, "hasListener"sv, 1, context, port, has_listener, tag);
    define_function(realm, *event, "hasListeners"sv, 0, context, port, has_listeners, tag);
    return event;
}

StringView event_name(ListenerKind kind) {
    switch (kind) {
    case ListenerKind::RuntimeOnMessage:
        return "runtime.onMessage"sv;
    case ListenerKind::RuntimeOnConnect:
        return "runtime.onConnect"sv;
    case ListenerKind::RuntimeOnInstalled:
        return "runtime.onInstalled"sv;
    case ListenerKind::RuntimeOnStartup:
        return "runtime.onStartup"sv;
    case ListenerKind::ActionOnClicked:
        return "action.onClicked"sv;
    case ListenerKind::TabsOnActivated:
        return "tabs.onActivated"sv;
    case ListenerKind::TabsOnUpdated:
        return "tabs.onUpdated"sv;
    case ListenerKind::TabsOnRemoved:
        return "tabs.onRemoved"sv;
    case ListenerKind::WindowsOnFocusChanged:
        return "windows.onFocusChanged"sv;
    case ListenerKind::PortOnMessage:
        return "runtime.Port.onMessage"sv;
    case ListenerKind::PortOnDisconnect:
        return "runtime.Port.onDisconnect"sv;
    case ListenerKind::StorageOnChanged:
        return "storage.onChanged"sv;
    case ListenerKind::LocalOnChanged:
        return "storage.local.onChanged"sv;
    case ListenerKind::SessionOnChanged:
        return "storage.session.onChanged"sv;
    }
    VERIFY_NOT_REACHED();
}

JS::ThrowCompletionOr<JS::Value> add_listener(u64 context_id, u64 port_id, u8 tag, JS::VM& vm) {
    auto kind = static_cast<ListenerKind>(tag);
    // As a live Chrome run showed: no listener, or one that is not a function, is ignored; a second argument is a
    // filter, which these events do not support.
    if (vm.argument_count() == 0 || !vm.argument(0).is_function())
        return JS::js_undefined();
    if (vm.argument_count() > 1)
        return vm.throw_completion<JS::TypeError>(Utf16String::from_utf8("This event does not support filters"sv));
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto& list = listeners_of(*context, port_id, kind);
    auto& function = vm.argument(0).as_object();
    for (auto const& existing : list) {
        if (existing.ptr() == &function)
            return JS::js_undefined();
    }
    list.append(GC::make_root(function));
    if (kind >= ListenerKind::StorageOnChanged && context->kind == ContextKind::ServiceWorker &&
        !context->storage_listen_sent) {
        context->storage_listen_sent = true;
        context->transport->storage_request(context_id, 0, "{\"listen\":true}"_string);
    }
    return JS::js_undefined();
}

JS::ThrowCompletionOr<JS::Value> remove_listener(u64 context_id, u64 port_id, u8 tag, JS::VM& vm) {
    auto kind = static_cast<ListenerKind>(tag);
    if (vm.argument_count() != 1 || !vm.argument(0).is_function())
        return invalid_call(vm, ByteString::formatted("{}.removeListener(function callback)", event_name(kind)),
                            "No matching signature."sv);
    if (auto* context = find_context(context_id)) {
        auto& function = vm.argument(0).as_object();
        listeners_of(*context, port_id, kind).remove_all_matching([&](auto const& existing) {
            return existing.ptr() == &function;
        });
    }
    return JS::js_undefined();
}

JS::ThrowCompletionOr<JS::Value> has_listener(u64 context_id, u64 port_id, u8 tag, JS::VM& vm) {
    auto kind = static_cast<ListenerKind>(tag);
    if (vm.argument_count() != 1 || !vm.argument(0).is_function())
        return invalid_call(vm, ByteString::formatted("{}.hasListener(function callback)", event_name(kind)),
                            "No matching signature."sv);
    if (auto* context = find_context(context_id)) {
        auto& function = vm.argument(0).as_object();
        for (auto const& existing : listeners_of(*context, port_id, kind)) {
            if (existing.ptr() == &function)
                return JS::Value(true);
        }
    }
    return JS::Value(false);
}

JS::ThrowCompletionOr<JS::Value> has_listeners(u64 context_id, u64 port_id, u8 tag, JS::VM&) {
    auto kind = static_cast<ListenerKind>(tag);
    auto* context = find_context(context_id);
    return JS::Value(context && !listeners_of(*context, port_id, kind).is_empty());
}

// The Port object a listener or a caller of connect() gets.
GC::Ref<JS::Object> make_port_object(Context& context, u64 context_id, Port& port, Optional<JS::Value> sender) {
    auto& realm = *context.realm;
    auto object = plain_object(realm);
    set_property(*object, "name"sv, js_string(JS::VM::the(), port.name));
    if (sender.has_value())
        set_property(*object, "sender"sv, *sender);
    define_function(realm, *object, "postMessage"sv, 1, context_id, port.id, port_post_message);
    define_function(realm, *object, "disconnect"sv, 0, context_id, port.id, port_disconnect);
    set_property(*object, "onMessage"sv, make_event(realm, context_id, ListenerKind::PortOnMessage, port.id));
    set_property(*object, "onDisconnect"sv, make_event(realm, context_id, ListenerKind::PortOnDisconnect, port.id));
    return object;
}

// ---------------------------------------------------------------------------------------------------------------------
// One-off messages

struct SendArguments {
    Optional<String> target;
    JS::Value message;
    JS::Value callback;
};

// Chrome's own rules (messaging_util.cc, GetSendMessageArguments): the last argument that is a function is the
// callback; one remaining argument is the message; two are (extensionId, message) if the first could be an ID and
// otherwise (message, options); three are (extensionId, message, options).
JS::ThrowCompletionOr<SendArguments> parse_send_arguments(JS::VM& vm) {
    auto const signature = send_message_signature;
    auto count = vm.argument_count();
    if (count == 0 || count > 4)
        return invalid_call(vm, signature, "No matching signature."sv);
    SendArguments result;
    if (vm.argument(count - 1).is_function()) {
        result.callback = vm.argument(count - 1);
        --count;
    }
    if (count >= 4 || count == 0)
        return invalid_call(vm, signature, "No matching signature."sv);
    JS::Value id = JS::js_null();
    JS::Value options = JS::js_null();
    if (count == 1) {
        result.message = vm.argument(0);
    } else if (count == 2) {
        if (vm.argument(0).is_string() || vm.argument(0).is_nullish()) {
            id = vm.argument(0);
            result.message = vm.argument(1);
        } else {
            result.message = vm.argument(0);
            options = vm.argument(1);
        }
    } else {
        id = vm.argument(0);
        result.message = vm.argument(1);
        options = vm.argument(2);
    }
    if (!id.is_nullish() && !id.is_string())
        return invalid_call(vm, signature, "No matching signature."sv);
    if (!options.is_nullish() && !options.is_object())
        return invalid_call(vm, signature, "No matching signature."sv);
    if (id.is_string())
        result.target = TRY(id.to_utf16_string(vm)).to_utf8();
    return result;
}

JS::ThrowCompletionOr<JS::Value> runtime_send_message(u64 context_id, u64, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto arguments = TRY(parse_send_arguments(vm));
    auto json = TRY(serialize(vm, arguments.message, send_message_signature));

    auto port = make<Port>();
    port->id = ++context->next_port;
    port->is_sender = true;
    port->is_one_shot = true;
    JS::Value returned = JS::js_undefined();
    if (arguments.callback.is_function()) {
        port->callback = GC::make_root(arguments.callback.as_object());
    } else {
        // A call with no callback answers with a promise of this realm.
        auto capability = TRY(JS::new_promise_capability(vm, vm.current_realm()->intrinsics().promise_constructor()));
        port->resolve = GC::Root<JS::Object>(*capability->resolve());
        port->reject = GC::Root<JS::Object>(*capability->reject());
        returned = JS::Value(capability->promise().ptr());
    }
    auto id = port->id;
    context->ports.set(id, move(port));
    context->transport->open_channel(context_id, id, arguments.target.value_or(String{}), {}, true, json);
    return returned;
}

// The answer, or the end, of a request this context sent.
void complete_request(Context& context, Port& request, Optional<JS::Value> response, DisconnectReason reason,
                      String const& error) {
    auto& vm = JS::VM::the();
    Web::HTML::TemporaryExecutionContext execution_context(*context.realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    auto callback = request.callback;
    auto resolve = request.resolve;
    auto reject = request.reject;
    context.ports.remove(request.id);

    if (response.has_value()) {
        if (callback) {
            JS::Value argument = *response;
            call_with_last_error(context, *callback, {}, {&argument, 1});
        } else {
            (void)JS::call(vm, JS::Value(resolve.ptr()), JS::js_undefined(), *response);
        }
        return;
    }

    // No answer. A callback is told with `lastError` (the port closing is an error to it); a promise resolves with
    // nothing if the receivers simply did not answer, and rejects for any other failure.
    auto text = error_text(reason, error);
    if (callback) {
        if (text.is_empty())
            text = MUST(String::from_utf8(closed_before_response));
        call_with_last_error(context, *callback, text, {});
    } else if (reason == DisconnectReason::Closed || reason == DisconnectReason::NoResponse) {
        (void)JS::call(vm, JS::Value(resolve.ptr()), JS::js_undefined(), JS::js_undefined());
    } else {
        auto rejection = JS::Error::create(*context.realm, Utf16String::from_utf8(text));
        (void)JS::call(vm, JS::Value(reject.ptr()), JS::js_undefined(), rejection);
    }
}

// What a receiver of a one-off message sends back, and ends the request with.
JS::ThrowCompletionOr<JS::Value> send_response(u64 context_id, u64 port_id, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    auto* port = context ? find_port(*context, port_id) : nullptr;
    // A listener can answer after the request has ended, or a second time; that goes nowhere.
    if (!port || port->is_sender)
        return JS::js_undefined();
    auto value = vm.argument_count() > 0 ? vm.argument(0) : JS::js_undefined();
    auto json = serialize(vm, value);
    context->ports.remove(port_id);
    if (json.is_error()) {
        context->transport->close_port(context_id, port_id, DisconnectReason::Error,
                                       MUST(String::from_utf8(could_not_serialize)));
        return json.release_error();
    }
    context->transport->post_message(context_id, port_id, json.value());
    return JS::js_undefined();
}

// A rejected promise from a listener is the listener's error: its message, if it is an Error, goes to the sender.
JS::ThrowCompletionOr<JS::Value> promise_rejected(u64 context_id, u64 port_id, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context || !find_port(*context, port_id))
        return JS::js_undefined();
    context->ports.remove(port_id);
    auto message = error_message_of(vm, vm.argument(0));
    context->transport->close_port(
        context_id, port_id, DisconnectReason::Error,
        message.value_or("A runtime.onMessage listener's promise rejected without an Error"_string));
    return JS::js_undefined();
}

void receive_one_shot(Context& context, u64 context_id, u64 port_id, String const& message, String const& sender) {
    auto& vm = JS::VM::the();
    auto listeners = context.runtime_listeners[static_cast<size_t>(ListenerKind::RuntimeOnMessage)];
    // Nothing is listening: the request cannot be taken here, and the browser is told so.
    if (listeners.is_empty()) {
        context.transport->close_port(context_id, port_id, DisconnectReason::NoReceiver, {});
        return;
    }
    auto port = make<Port>();
    port->id = port_id;
    context.ports.set(port_id, move(port));

    auto& realm = *context.realm;
    Web::HTML::TemporaryExecutionContext execution_context(realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    auto value = deserialize(vm, message);
    auto sender_value = deserialize(vm, sender);
    if (value.is_error() || sender_value.is_error()) {
        context.ports.remove(port_id);
        context.transport->close_port(context_id, port_id, DisconnectReason::Closed, {});
        return;
    }
    auto responder = make_function(realm, "sendResponse"sv, 1, context_id, port_id, send_response);

    bool replies_later = false;
    for (auto const& listener : listeners) {
        Array<JS::Value, 3> arguments{value.value(), sender_value.value(), responder};
        auto result = JS::call(vm, JS::Value(listener.ptr()), JS::js_undefined(), arguments.span());
        if (result.is_error()) {
            // A listener that throws ends the request, with its message, as Chrome does.
            auto text = error_message_of(vm, result.error_value());
            if (find_context(context_id) && find_port(context, port_id)) {
                context.ports.remove(port_id);
                context.transport->close_port(
                    context_id, port_id, DisconnectReason::Error,
                    text.value_or("Error message from listener couldn't be parsed or was empty."_string));
            }
            continue;
        }
        auto returned = result.release_value();
        if (returned.is_boolean() && returned.as_bool())
            replies_later = true;
        if (returned.is_object() && is<JS::Promise>(returned.as_object())) {
            replies_later = true;
            auto& then = returned.as_object();
            auto then_function = then.get("then"_utf16_fly_string);
            if (!then_function.is_error() && then_function.value().is_function()) {
                auto rejected = make_function(realm, ""sv, 1, context_id, port_id, promise_rejected);
                (void)JS::call(vm, then_function.value(), returned, responder, rejected);
            }
        }
    }
    // The request is still open only if a listener said it would answer. Otherwise it is closed here, and the other
    // receivers, if any, may still answer.
    if (auto* still = find_context(context_id); still && find_port(*still, port_id) && !replies_later) {
        still->ports.remove(port_id);
        still->transport->close_port(context_id, port_id, DisconnectReason::NoResponse, {});
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Connections

JS::ThrowCompletionOr<JS::Value> runtime_connect(u64 context_id, u64, u8, JS::VM& vm) {
    constexpr auto signature = "runtime.connect(optional string extensionId, optional object connectInfo)"sv;
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto count = vm.argument_count();
    if (count > 2)
        return invalid_call(vm, signature, "No matching signature."sv);
    JS::Value id = JS::js_null();
    JS::Value info = JS::js_null();
    if (count == 1) {
        if (vm.argument(0).is_string())
            id = vm.argument(0);
        else
            info = vm.argument(0);
    } else if (count == 2) {
        id = vm.argument(0);
        info = vm.argument(1);
    }
    if (!id.is_nullish() && !id.is_string())
        return invalid_call(vm, signature, "No matching signature."sv);
    if (!info.is_nullish() && !info.is_object())
        return invalid_call(vm, signature, "No matching signature."sv);
    String name;
    if (info.is_object()) {
        auto value = TRY(info.as_object().get("name"_utf16_fly_string));
        if (!value.is_undefined()) {
            if (!value.is_string())
                return invalid_call(vm, signature,
                                    ByteString::formatted("Error at parameter 'connectInfo': Error at property 'name': "
                                                          "Invalid type: expected string, found {}.",
                                                          type_name(value)));
            name = TRY(value.to_utf16_string(vm)).to_utf8();
        }
    }
    String target;
    if (id.is_string())
        target = TRY(id.to_utf16_string(vm)).to_utf8();

    auto port = make<Port>();
    port->id = ++context->next_port;
    port->is_sender = true;
    port->name = name;
    auto& stored = *port;
    context->ports.set(stored.id, move(port));
    auto object = make_port_object(*context, context_id, stored, {});
    stored.object = GC::make_root(object);
    context->transport->open_channel(context_id, stored.id, target, name, false, "null"_string);
    return object;
}

void receive_connection(Context& context, u64 context_id, u64 port_id, String const& name, String const& sender) {
    auto& vm = JS::VM::the();
    auto listeners = context.runtime_listeners[static_cast<size_t>(ListenerKind::RuntimeOnConnect)];
    if (listeners.is_empty()) {
        context.transport->close_port(context_id, port_id, DisconnectReason::NoReceiver, {});
        return;
    }
    Web::HTML::TemporaryExecutionContext execution_context(*context.realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    auto sender_value = deserialize(vm, sender);
    if (sender_value.is_error()) {
        context.transport->close_port(context_id, port_id, DisconnectReason::Closed, {});
        return;
    }
    auto port = make<Port>();
    port->id = port_id;
    port->name = name;
    auto& stored = *port;
    context.ports.set(port_id, move(port));
    auto object = make_port_object(context, context_id, stored, sender_value.value());
    stored.object = GC::make_root(object);
    JS::Value argument = object;
    call_listeners(context, listeners, {&argument, 1});
}

// ---------------------------------------------------------------------------------------------------------------------
// The rest of `chrome.runtime`

// `*` matches any run of characters, `/` included, as in a `web_accessible_resources` pattern. Iterative, so a hostile
// manifest cannot make it recurse.
bool glob_matches(StringView pattern, StringView text) {
    size_t p = 0, t = 0;
    Optional<size_t> star;
    size_t resume = 0;
    while (t < text.length()) {
        if (p < pattern.length() && pattern[p] == '*') {
            star = p++;
            resume = t;
        } else if (p < pattern.length() && pattern[p] == text[t]) {
            ++p;
            ++t;
        } else if (star.has_value()) {
            p = *star + 1;
            t = ++resume;
        } else {
            return false;
        }
    }
    while (p < pattern.length() && pattern[p] == '*')
        ++p;
    return p == pattern.length();
}

ByteString percent_decoded(StringView text) {
    StringBuilder out;
    for (size_t index = 0; index < text.length(); ++index) {
        if (text[index] == '%' && index + 2 < text.length() && AK::is_ascii_hex_digit(text[index + 1]) &&
            AK::is_ascii_hex_digit(text[index + 2])) {
            out.append(static_cast<char>((AK::parse_ascii_hex_digit(text[index + 1]) << 4) |
                                         AK::parse_ascii_hex_digit(text[index + 2])));
            index += 2;
        } else {
            out.append(text[index]);
        }
    }
    return out.to_byte_string();
}

JS::ThrowCompletionOr<JS::Value> runtime_get_url(u64 context_id, u64, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    if (vm.argument_count() != 1 || !vm.argument(0).is_string())
        return invalid_call(vm, "runtime.getURL(string path)"sv,
                            vm.argument_count() == 1 ? ByteString::formatted("Invalid type: expected string, found {}.",
                                                                             type_name(vm.argument(0)))
                                                     : ByteString("No matching signature."sv));
    auto path = TRY(vm.argument(0).to_utf16_string(vm)).to_utf8();
    auto view = path.bytes_as_string_view();
    if (view.starts_with('/'))
        view = view.substring_view(1);
    // A resource listed with `use_dynamic_url` is named by the per-session host, not the extension's ID. A query or
    // fragment is not part of the name that is matched.
    auto encoded_name = view.substring_view(0, view.find_any_of("?#"sv).value_or(view.length()));
    // A request for the URL is matched on the decoded path, so the name is too: `dyn/%61.js` is `dyn/a.js`.
    auto name = percent_decoded(encoded_name);
    auto host = context->opening.extension;
    auto const& environment = context->environment;
    if (!environment.dynamic_host.is_empty() &&
        any_of(environment.dynamic_patterns, [&](auto const& pattern) { return glob_matches(pattern, name.view()); }))
        host = environment.dynamic_host;
    return js_string(vm, MUST(String::formatted("chrome-extension://{}/{}", host, view)));
}

JS::ThrowCompletionOr<JS::Value> runtime_get_manifest(u64 context_id, u64, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    // A new object each time, so one caller's change is not another's.
    return deserialize(vm, context->opening.manifest);
}

JS::ThrowCompletionOr<JS::Value> runtime_last_error(u64 context_id, u64, u8, JS::VM&) {
    auto* context = find_context(context_id);
    if (!context || !context->has_last_error)
        return JS::js_undefined();
    return JS::Value(context->last_error.ptr());
}

JS::ThrowCompletionOr<JS::Value> runtime_reload(u64 context_id, u64, u8, JS::VM&) {
    if (auto* context = find_context(context_id))
        context->transport->request_reload(context_id);
    return JS::js_undefined();
}

JS::ThrowCompletionOr<JS::Value> runtime_get_contexts(u64 context_id, u64, u8, JS::VM& vm) {
    constexpr auto signature = "runtime.getContexts(object filter)"sv;
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto count = vm.argument_count();
    JS::Value callback = JS::js_undefined();
    if (count > 0 && vm.argument(count - 1).is_function()) {
        callback = vm.argument(count - 1);
        --count;
    }
    if (count != 1 || !vm.argument(0).is_object())
        return invalid_call(vm, signature, "No matching signature."sv);
    auto filter = TRY(serialize(vm, vm.argument(0)));
    auto listing = context->transport->list_contexts(context_id, filter);
    auto list = listing.is_empty() ? JS::ThrowCompletionOr<JS::Value>{vm.throw_completion<JS::Error>(
                                         Utf16String::from_utf8("runtime.getContexts is not available here."sv))}
                                   : deserialize(vm, listing);

    if (callback.is_function()) {
        JS::Value argument = list.is_error() ? JS::js_undefined() : list.value();
        (void)JS::call(vm, callback, JS::js_undefined(), argument);
        return JS::js_undefined();
    }
    auto capability = TRY(JS::new_promise_capability(vm, vm.current_realm()->intrinsics().promise_constructor()));
    if (list.is_error())
        (void)JS::call(vm, JS::Value(capability->reject()), JS::js_undefined(), list.error_value());
    else
        (void)JS::call(vm, JS::Value(capability->resolve()), JS::js_undefined(), list.value());
    return capability->promise();
}

// ---------------------------------------------------------------------------------------------------------------------
// chrome.i18n
//
// The browser process resolves the catalogs (see `elaris-extensions/src/i18n.rs`, which checks them against Chromium);
// what is left to do here is look a name up and substitute, so that `getMessage` stays synchronous.

// Chromium's `ReplaceStringPlaceholders`: `$1` and up (more digits are one number) take a substitution, a run of `$`s
// after a `$` is kept, and a `$` that ends the text, or is followed by anything else, is dropped.
String replace_placeholders(StringView text, Vector<String> const& substitutions) {
    StringBuilder out;
    size_t i = 0;
    while (i < text.length()) {
        if (text[i] != '$') {
            out.append(text[i++]);
            continue;
        }
        if (++i >= text.length())
            break;
        if (text[i] == '$') {
            while (i < text.length() && text[i] == '$') {
                out.append('$');
                ++i;
            }
        } else if (is_ascii_digit(text[i])) {
            size_t index = 0;
            while (i < text.length() && is_ascii_digit(text[i]))
                index = min<size_t>(index * 10 + (text[i++] - '0'), 1'000'000);
            if (index >= 1 && index <= substitutions.size())
                out.append(substitutions[index - 1]);
        }
    }
    return MUST(out.to_string());
}

constexpr size_t maximum_substitutions = 9;

JS::ThrowCompletionOr<JS::Value> i18n_get_message(u64 context_id, u64, u8, JS::VM& vm) {
    constexpr auto signature =
        "i18n.getMessage(string messageName, optional any substitutions, optional object options)"sv;
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto count = vm.argument_count();
    auto no_match = [&] { return invalid_call(vm, signature, "No matching signature."sv); };
    if (count < 1 || count > 3 || !vm.argument(0).is_string())
        return no_match();
    auto optional_object = count == 3 ? vm.argument(2) : JS::js_undefined();
    if (!optional_object.is_undefined() && !optional_object.is_null() && !optional_object.is_object())
        return no_match();

    // A string is one substitution and an array is its items, each as text; any other value is ignored, as in Chromium.
    Vector<String> substitutions;
    if (count >= 2) {
        auto value = vm.argument(1);
        if (value.is_string()) {
            substitutions.append(TRY(value.to_utf16_string(vm)).to_utf8());
        } else if (value.is_object() && is<JS::Array>(value.as_object())) {
            auto& array = static_cast<JS::Array&>(value.as_object());
            auto length = TRY(JS::length_of_array_like(vm, array));
            if (length > maximum_substitutions)
                return JS::js_undefined();
            for (size_t index = 0; index < length; ++index) {
                auto item = TRY(array.get(JS::PropertyKey{static_cast<u32>(index)}));
                substitutions.append(TRY(item.to_utf16_string(vm)).to_utf8());
            }
        }
    }
    bool escape_lt = false;
    if (optional_object.is_object()) {
        auto flag = TRY(optional_object.as_object().get("escapeLt"_utf16_fly_string));
        escape_lt =
            flag.is_boolean() ? flag.as_bool() : !(flag.is_nullish() || (flag.is_number() && flag.as_double() == 0));
    }

    auto name = TRY(vm.argument(0).to_utf16_string(vm)).to_utf8().to_ascii_lowercase();
    auto const message = context->environment.messages.get(name);
    // `escapeLt` escapes the translation, not what is substituted into it.
    auto source = message.has_value() ? message.value() : String{};
    if (escape_lt)
        source = MUST(source.replace("<"sv, "&lt;"sv, ReplaceMode::All));
    return js_string(vm, replace_placeholders(source.bytes_as_string_view(), substitutions));
}

JS::ThrowCompletionOr<JS::Value> i18n_get_ui_language(u64 context_id, u64, u8, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    return js_string(vm, context->environment.ui_language);
}

JS::ThrowCompletionOr<JS::Value> i18n_get_accept_languages(u64 context_id, u64, u8, JS::VM& vm) {
    constexpr auto signature = "i18n.getAcceptLanguages(optional function callback)"sv;
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto count = vm.argument_count();
    if (count > 1 || (count == 1 && !vm.argument(0).is_function() && !vm.argument(0).is_undefined()))
        return invalid_call(vm, signature, "No matching signature."sv);
    auto languages = MUST(JS::Array::create(*vm.current_realm(), 0));
    for (size_t index = 0; index < context->environment.accept_languages.size(); ++index)
        MUST(languages->create_data_property_or_throw(JS::PropertyKey{static_cast<u32>(index)},
                                                      js_string(vm, context->environment.accept_languages[index])));
    if (count == 1 && vm.argument(0).is_function()) {
        // `returns_async`: the callback runs after this call has returned, as a promise reaction does.
        auto settled = TRY(JS::new_promise_capability(vm, vm.current_realm()->intrinsics().promise_constructor()));
        (void)JS::call(vm, JS::Value(settled->resolve()), JS::js_undefined(), languages);
        auto then = TRY(settled->promise()->get(vm.names.then));
        (void)JS::call(vm, then, JS::Value(settled->promise()), vm.argument(0));
        return JS::js_undefined();
    }
    auto capability = TRY(JS::new_promise_capability(vm, vm.current_realm()->intrinsics().promise_constructor()));
    (void)JS::call(vm, JS::Value(capability->resolve()), JS::js_undefined(), languages);
    return capability->promise();
}

GC::Ref<JS::Object> make_i18n(JS::Realm& realm, u64 id) {
    auto i18n = plain_object(realm);
    define_function(realm, *i18n, "getMessage"sv, 1, id, 0, i18n_get_message);
    define_function(realm, *i18n, "getUILanguage"sv, 0, id, 0, i18n_get_ui_language);
    define_function(realm, *i18n, "getAcceptLanguages"sv, 0, id, 0, i18n_get_accept_languages);
    return i18n;
}

// ---------------------------------------------------------------------------------------------------------------------
// chrome.storage

enum class StorageOp : u8 { Get, GetKeys, GetBytesInUse, Set, Remove, Clear, SetAccessLevel };

StringView storage_signature(StorageOp op) {
    switch (op) {
    case StorageOp::Get:
        return "storage.get(optional [string|array|object] keys, optional function callback)"sv;
    case StorageOp::GetKeys:
        return "storage.getKeys(optional function callback)"sv;
    case StorageOp::GetBytesInUse:
        return "storage.getBytesInUse(optional [string|array] keys, optional function callback)"sv;
    case StorageOp::Set:
        return "storage.set(object items, optional function callback)"sv;
    case StorageOp::Remove:
        return "storage.remove([string|array] keys, optional function callback)"sv;
    case StorageOp::Clear:
        return "storage.clear(optional function callback)"sv;
    case StorageOp::SetAccessLevel:
        return "storage.setAccessLevel(object accessOptions, optional function callback)"sv;
    }
    VERIFY_NOT_REACHED();
}

// Chrome's value converter (V8ValueConverter), which is not JSON.stringify: a value that cannot be stored is left out
// of an object and is null in an array, a cycle is null, getters run, `toJSON` does not, and a typed array or a buffer
// is an error. The copy it returns holds only what JSON can say, so its text is what the store keeps.
struct StorageWalk {
    Vector<JS::Object const*> ancestors;
    // Values visited so far. Shared objects are copied once per reference, so a small graph can name a huge tree.
    size_t visited{0};
};

JS::ThrowCompletionOr<Optional<JS::Value>> storage_convert(JS::Realm& realm, JS::Value value, size_t depth,
                                                           StorageWalk& walk) {
    auto& vm = realm.vm();
    if (++walk.visited > max_storage_values)
        return vm.throw_completion<JS::Error>(Utf16String::from_utf8(storage_too_large));
    if (value.is_undefined() || value.is_function() || value.is_symbol() || value.is_bigint())
        return Optional<JS::Value>{};
    if (value.is_number() && !value.is_finite_number())
        return Optional<JS::Value>{};
    if (!value.is_object())
        return Optional<JS::Value>{value};

    auto& object = value.as_object();
    if (object.is_typed_array() || object.is_array_buffer())
        return vm.throw_completion<JS::Error>(Utf16String::from_utf8(storage_not_serializable));
    // Past the limit an object is kept but emptied, as in Chrome: what is nested in it is not.
    if (depth >= max_storage_depth) {
        if (is<JS::Array>(object))
            return Optional<JS::Value>{JS::Value(TRY(JS::Array::create(realm, 0)).ptr())};
        return Optional<JS::Value>{JS::Value(plain_object(realm).ptr())};
    }
    if (walk.ancestors.contains_slow(&object))
        return Optional<JS::Value>{JS::js_null()};
    walk.ancestors.append(&object);
    ScopeGuard leave{[&] { walk.ancestors.take_last(); }};

    if (is<JS::Array>(object)) {
        auto length = TRY(JS::length_of_array_like(vm, object));
        auto result = TRY(JS::Array::create(realm, 0));
        result->set_prototype(nullptr);
        for (size_t index = 0; index < length; ++index) {
            auto item = TRY(object.get(JS::PropertyKey{static_cast<u32>(index)}));
            auto converted = TRY(storage_convert(realm, item, depth + 1, walk));
            TRY(result->create_data_property_or_throw(JS::PropertyKey{static_cast<u32>(index)},
                                                      converted.value_or(JS::js_null())));
        }
        return Optional<JS::Value>{JS::Value(result.ptr())};
    }
    // Without a prototype, so that no inherited `toJSON` can be reached when the copy is serialized.
    auto result = JS::Object::create(realm, nullptr);
    auto keys = TRY(object.enumerable_own_property_names(JS::Object::PropertyKind::Key));
    for (auto key : keys) {
        auto property = TRY(JS::PropertyKey::from_value(vm, key));
        auto item = TRY(object.get(property));
        auto converted = TRY(storage_convert(realm, item, depth + 1, walk));
        if (converted.has_value())
            TRY(result->create_data_property_or_throw(property, *converted));
    }
    return Optional<JS::Value>{JS::Value(result.ptr())};
}

// The text of a value as the store keeps it.
JS::ThrowCompletionOr<String> storage_text(JS::VM& vm, JS::Value value) {
    StorageWalk walk;
    auto converted = TRY(storage_convert(*vm.current_realm(), value, 0, walk));
    return serialize(vm, converted.value_or(JS::js_null()));
}

// A list of key names: a string or an array of strings. Empty if the value is neither; a non-string in an array is
// reported by the caller.
struct KeyList {
    bool valid{false};
    bool all_strings{true};
    Vector<String> keys;
};

JS::ThrowCompletionOr<KeyList> storage_keys(JS::VM& vm, JS::Value value) {
    KeyList list;
    if (value.is_string()) {
        list.valid = true;
        list.keys.append(TRY(value.to_utf16_string(vm)).to_utf8());
    } else if (value.is_object() && is<JS::Array>(value.as_object())) {
        list.valid = true;
        auto length = TRY(JS::length_of_array_like(vm, value.as_object()));
        for (size_t index = 0; index < length; ++index) {
            auto item = TRY(value.as_object().get(JS::PropertyKey{static_cast<u32>(index)}));
            if (!item.is_string()) {
                list.all_strings = false;
                break;
            }
            list.keys.append(TRY(item.to_utf16_string(vm)).to_utf8());
        }
    }
    return list;
}

JsonArray json_array_of(Vector<String> const& keys) {
    JsonArray array;
    for (auto const& key : keys)
        array.must_append(JsonValue(key));
    return array;
}

JS::ThrowCompletionOr<JS::Value> storage_method(u64 context_id, u64 area, u8 tag, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto op = static_cast<StorageOp>(tag);
    auto const signature = storage_signature(op);
    auto no_match = [&] { return invalid_call(vm, signature, "No matching signature."sv); };

    // The last argument, if it is a function, is the callback; the others are the call's own.
    auto count = vm.argument_count();
    JS::Value callback = JS::js_undefined();
    if (count > 0 && vm.argument(count - 1).is_function()) {
        callback = vm.argument(count - 1);
        --count;
    }
    auto argument = [&](size_t index) { return vm.argument(index); };

    JsonObject request;
    request.set("area"sv, area == 0 ? "local"sv : "session"sv);
    StringView operation;
    bool has_result = true;
    switch (op) {
    case StorageOp::Get: {
        operation = "get"sv;
        if (count > 1)
            return no_match();
        if (count == 1 && !argument(0).is_nullish()) {
            if (argument(0).is_object() && !is<JS::Array>(argument(0).as_object()) && !argument(0).is_function()) {
                operation = "getWithDefaults"sv;
                request.set("defaults"sv, JsonValue::from_string(TRY(storage_text(vm, argument(0)))).release_value());
            } else {
                auto list = TRY(storage_keys(vm, argument(0)));
                if (!list.valid)
                    return no_match();
                if (!list.all_strings)
                    return invalid_call(vm, signature, "Error at parameter 'keys': Value did not match any choice."sv);
                request.set("keys"sv, json_array_of(list.keys));
            }
        }
        break;
    }
    case StorageOp::GetKeys:
        operation = "getKeys"sv;
        if (count != 0)
            return no_match();
        break;
    case StorageOp::GetBytesInUse: {
        operation = "getBytesInUse"sv;
        if (count > 1)
            return no_match();
        if (count == 1 && !argument(0).is_nullish()) {
            auto list = TRY(storage_keys(vm, argument(0)));
            if (!list.valid || !list.all_strings)
                return no_match();
            request.set("keys"sv, json_array_of(list.keys));
        }
        break;
    }
    case StorageOp::Set:
        operation = "set"sv;
        has_result = false;
        if (count != 1 || !argument(0).is_object() || is<JS::Array>(argument(0).as_object()) ||
            argument(0).is_function())
            return no_match();
        request.set("items"sv, JsonValue::from_string(TRY(storage_text(vm, argument(0)))).release_value());
        break;
    case StorageOp::Remove: {
        operation = "remove"sv;
        has_result = false;
        if (count != 1)
            return no_match();
        auto list = TRY(storage_keys(vm, argument(0)));
        if (!list.valid || !list.all_strings)
            return no_match();
        request.set("keys"sv, json_array_of(list.keys));
        break;
    }
    case StorageOp::Clear:
        operation = "clear"sv;
        has_result = false;
        if (count != 0)
            return no_match();
        break;
    case StorageOp::SetAccessLevel: {
        operation = "setAccessLevel"sv;
        has_result = false;
        if (count != 1 || !argument(0).is_object() || is<JS::Array>(argument(0).as_object()) ||
            argument(0).is_function())
            return no_match();
        auto level = TRY(argument(0).as_object().get("accessLevel"_utf16_fly_string));
        auto const at_level = "Error at parameter 'accessOptions': Error at property 'accessLevel': "sv;
        if (level.is_undefined())
            return invalid_call(vm, signature,
                                "Error at parameter 'accessOptions': Missing required property 'accessLevel'."sv);
        if (!level.is_string())
            return invalid_call(
                vm, signature,
                ByteString::formatted("{}Invalid type: expected string, found {}.", at_level, type_name(level)));
        auto text = TRY(level.to_utf16_string(vm)).to_utf8();
        if (text != "TRUSTED_CONTEXTS"sv && text != "TRUSTED_AND_UNTRUSTED_CONTEXTS"sv)
            return invalid_call(vm, signature,
                                ByteString::formatted("{}Value must be one of TRUSTED_AND_UNTRUSTED_CONTEXTS, "
                                                      "TRUSTED_CONTEXTS.",
                                                      at_level));
        request.set("level"sv, text);
        break;
    }
    }
    request.set("op"sv, operation);

    auto call = make<StorageCall>();
    call->has_result = has_result;
    JS::Value returned = JS::js_undefined();
    if (callback.is_function()) {
        call->callback = GC::make_root(callback.as_object());
    } else {
        auto capability = TRY(JS::new_promise_capability(vm, vm.current_realm()->intrinsics().promise_constructor()));
        call->resolve = GC::Root<JS::Object>(*capability->resolve());
        call->reject = GC::Root<JS::Object>(*capability->reject());
        returned = JS::Value(capability->promise().ptr());
    }
    auto id = ++context->next_storage_call;
    context->storage_calls.set(id, move(call));
    context->transport->storage_request(context_id, id, request.serialized());
    return returned;
}

GC::Ref<JS::Object> make_storage_area(JS::Realm& realm, u64 context, u64 area) {
    auto object = plain_object(realm);
    set_property(*object, "QUOTA_BYTES"sv, JS::Value(static_cast<double>(storage_quota_bytes)));
    define_function(realm, *object, "get"sv, 2, context, area, storage_method, static_cast<u8>(StorageOp::Get));
    define_function(realm, *object, "getKeys"sv, 1, context, area, storage_method, static_cast<u8>(StorageOp::GetKeys));
    define_function(realm, *object, "getBytesInUse"sv, 2, context, area, storage_method,
                    static_cast<u8>(StorageOp::GetBytesInUse));
    define_function(realm, *object, "set"sv, 2, context, area, storage_method, static_cast<u8>(StorageOp::Set));
    define_function(realm, *object, "remove"sv, 2, context, area, storage_method, static_cast<u8>(StorageOp::Remove));
    define_function(realm, *object, "clear"sv, 1, context, area, storage_method, static_cast<u8>(StorageOp::Clear));
    define_function(realm, *object, "setAccessLevel"sv, 2, context, area, storage_method,
                    static_cast<u8>(StorageOp::SetAccessLevel));
    set_property(
        *object, "onChanged"sv,
        make_event(realm, context, area == 0 ? ListenerKind::LocalOnChanged : ListenerKind::SessionOnChanged, 0));
    return object;
}

GC::Ref<JS::Object> make_storage(JS::Realm& realm, u64 context) {
    auto& vm = realm.vm();
    auto storage = plain_object(realm);
    set_property(*storage, "local"sv, make_storage_area(realm, context, 0));
    set_property(*storage, "session"sv, make_storage_area(realm, context, 1));
    set_property(*storage, "onChanged"sv, make_event(realm, context, ListenerKind::StorageOnChanged, 0));
    auto levels = plain_object(realm);
    for (auto name : {"TRUSTED_AND_UNTRUSTED_CONTEXTS"sv, "TRUSTED_CONTEXTS"sv})
        set_property(*levels, name, js_string(vm, name));
    set_property(*storage, "AccessLevel"sv, levels);
    return storage;
}

// `chrome.tabs` and `chrome.windows`. The browser owns its tabs and windows, so each method only forwards its
// arguments over the same channel `chrome.storage` uses (`"op":"host"`) and returns the answer. What an extension may
// see or do is decided there, from who the browser knows the caller to be; nothing here is a check.
struct HostMethod {
    StringView api;
    StringView name;
    size_t length;
    bool returns_value{true};
};

constexpr Array host_methods{
    HostMethod{"tabs"sv, "query"sv, 2},
    HostMethod{"tabs"sv, "get"sv, 2},
    HostMethod{"tabs"sv, "create"sv, 2},
    HostMethod{"tabs"sv, "update"sv, 3},
    HostMethod{"tabs"sv, "remove"sv, 2},
    HostMethod{"tabs"sv, "reload"sv, 3},
    HostMethod{"windows"sv, "get"sv, 3},
    HostMethod{"windows"sv, "getAll"sv, 2},
    HostMethod{"windows"sv, "getLastFocused"sv, 2},
    HostMethod{"windows"sv, "create"sv, 2},
    HostMethod{"windows"sv, "update"sv, 3},
    HostMethod{"windows"sv, "remove"sv, 2},
    HostMethod{"action"sv, "setIcon"sv, 1, false},
    HostMethod{"action"sv, "setTitle"sv, 1, false},
    HostMethod{"action"sv, "getTitle"sv, 1},
    HostMethod{"action"sv, "setPopup"sv, 1, false},
    HostMethod{"action"sv, "getPopup"sv, 1},
    HostMethod{"action"sv, "setBadgeText"sv, 1, false},
    HostMethod{"action"sv, "getBadgeText"sv, 1},
    HostMethod{"action"sv, "setBadgeBackgroundColor"sv, 1, false},
    HostMethod{"action"sv, "getBadgeBackgroundColor"sv, 1},
    HostMethod{"action"sv, "setBadgeTextColor"sv, 1, false},
    HostMethod{"action"sv, "getBadgeTextColor"sv, 1},
    HostMethod{"action"sv, "enable"sv, 1, false},
    HostMethod{"action"sv, "disable"sv, 1, false},
    HostMethod{"action"sv, "isEnabled"sv, 1},
    HostMethod{"action"sv, "openPopup"sv, 0, false},
};

JS::ThrowCompletionOr<JS::Value> host_method(u64 context_id, u64, u8 tag, JS::VM& vm) {
    auto* context = find_context(context_id);
    if (!context)
        return JS::js_undefined();
    auto const& method = host_methods[tag];
    auto count = vm.argument_count();
    JS::Value callback = JS::js_undefined();
    if (count > 0 && vm.argument(count - 1).is_function()) {
        callback = vm.argument(count - 1);
        --count;
    }
    // An omitted optional argument is not an argument: a trailing `undefined` goes, one in the middle is `null`.
    while (count > 0 && vm.argument(count - 1).is_undefined())
        --count;
    JsonArray arguments;
    for (size_t index = 0; index < count; ++index) {
        auto text = TRY(storage_text(vm, vm.argument(index)));
        arguments.must_append(JsonValue::from_string(text).release_value());
    }
    JsonObject request;
    request.set("op"sv, "host"sv);
    request.set("api"sv, method.api);
    request.set("method"sv, method.name);
    request.set("args"sv, move(arguments));

    auto call = make<StorageCall>();
    call->has_result = method.returns_value;
    JS::Value returned = JS::js_undefined();
    if (callback.is_function()) {
        call->callback = GC::make_root(callback.as_object());
    } else {
        auto capability = TRY(JS::new_promise_capability(vm, vm.current_realm()->intrinsics().promise_constructor()));
        call->resolve = GC::Root<JS::Object>(*capability->resolve());
        call->reject = GC::Root<JS::Object>(*capability->reject());
        returned = JS::Value(capability->promise().ptr());
    }
    auto id = ++context->next_storage_call;
    context->storage_calls.set(id, move(call));
    context->transport->storage_request(context_id, id, request.serialized());
    return returned;
}

GC::Ref<JS::Object> make_host_api(JS::Realm& realm, u64 context, StringView api) {
    auto object = plain_object(realm);
    for (size_t index = 0; index < host_methods.size(); ++index) {
        if (host_methods[index].api == api)
            define_function(realm, *object, host_methods[index].name, host_methods[index].length, context, 0,
                            host_method, static_cast<u8>(index));
    }
    auto constant = [&](StringView name, double value) { set_property(*object, name, JS::Value(value)); };
    if (api == "tabs"sv) {
        constant("TAB_ID_NONE"sv, -1);
    } else if (api == "windows"sv) {
        constant("WINDOW_ID_NONE"sv, -1);
        constant("WINDOW_ID_CURRENT"sv, -2);
    }
    return object;
}

// `opening.apis` is {"apis": [names], "environment": {...}|null}, composed by the browser process.
bool grants_api(String const& context_data, StringView name) {
    auto parsed = JsonValue::from_string(context_data);
    if (parsed.is_error() || !parsed.value().is_object())
        return false;
    auto apis = parsed.value().as_object().get_array("apis"sv);
    if (!apis.has_value())
        return false;
    bool found = false;
    apis->for_each([&](JsonValue const& entry) {
        if (entry.is_string() && entry.as_string() == name)
            found = true;
    });
    return found;
}

Environment parse_environment(String const& context_data) {
    Environment environment;
    auto parsed = JsonValue::from_string(context_data);
    if (parsed.is_error() || !parsed.value().is_object())
        return environment;
    auto object = parsed.value().as_object().get_object("environment"sv);
    if (!object.has_value())
        return environment;
    if (auto dynamic = object->get_object("dynamic"sv); dynamic.has_value()) {
        environment.dynamic_host = dynamic->get_string("host"sv).value_or({});
        if (auto patterns = dynamic->get_array("patterns"sv); patterns.has_value())
            patterns->for_each([&](JsonValue const& pattern) {
                if (pattern.is_string())
                    environment.dynamic_patterns.append(pattern.as_string());
            });
    }
    if (auto i18n = object->get_object("i18n"sv); i18n.has_value()) {
        environment.ui_language = i18n->get_string("ui_language"sv).value_or({});
        if (auto languages = i18n->get_array("accept_languages"sv); languages.has_value())
            languages->for_each([&](JsonValue const& language) {
                if (language.is_string())
                    environment.accept_languages.append(language.as_string());
            });
        if (auto messages = i18n->get_object("messages"sv); messages.has_value())
            messages->for_each_member([&](String const& name, JsonValue const& text) {
                if (text.is_string())
                    environment.messages.set(name, text.as_string());
            });
    }
    return environment;
}

} // namespace

void install_chrome(JS::Realm& realm, ContextKind kind, ContextOpening opening, ContextTransport* transport) {
    auto id = opening.context_id;
    VERIFY(id != 0);
    auto context = make<Context>();
    context->kind = kind;
    context->opening = move(opening);
    context->environment = parse_environment(context->opening.apis);
    context->transport = transport;
    context->realm = GC::make_root(realm);
    auto const extension = context->opening.extension;
    auto const context_apis = context->opening.apis;
    contexts().set(id, move(context));
    if (kind == ContextKind::ServiceWorker)
        g_worker_context = id;

    auto& vm = JS::VM::the();
    auto runtime = plain_object(realm);
    set_property(*runtime, "id"sv, js_string(vm, extension));
    define_function(realm, *runtime, "getURL"sv, 1, id, 0, runtime_get_url);
    define_function(realm, *runtime, "getManifest"sv, 0, id, 0, runtime_get_manifest);
    define_function(realm, *runtime, "sendMessage"sv, 4, id, 0, runtime_send_message);
    define_function(realm, *runtime, "connect"sv, 2, id, 0, runtime_connect);
    set_property(*runtime, "onMessage"sv, make_event(realm, id, ListenerKind::RuntimeOnMessage, 0));
    set_property(*runtime, "onConnect"sv, make_event(realm, id, ListenerKind::RuntimeOnConnect, 0));
    runtime->define_native_accessor(realm, "lastError"_utf16_fly_string, closure(id, 0, 0, runtime_last_error), nullptr,
                                    JS::Attribute::Configurable | JS::Attribute::Enumerable);
    // A content script has the messaging half. The rest belongs to the extension's own contexts.
    if (kind != ContextKind::ContentScript) {
        define_function(realm, *runtime, "getContexts"sv, 1, id, 0, runtime_get_contexts);
        define_function(realm, *runtime, "reload"sv, 0, id, 0, runtime_reload);
        set_property(*runtime, "onInstalled"sv, make_event(realm, id, ListenerKind::RuntimeOnInstalled, 0));
        set_property(*runtime, "onStartup"sv, make_event(realm, id, ListenerKind::RuntimeOnStartup, 0));
    }

    auto chrome = plain_object(realm);
    set_property(*chrome, "runtime"sv, runtime);
    // `chrome.i18n` needs no permission, and a content script has it too.
    set_property(*chrome, "i18n"sv, make_i18n(realm, id));
    // Only what the user granted: without the permission the API is absent, as it is in Chrome.
    if (grants_api(context_apis, "storage"sv))
        set_property(*chrome, "storage"sv, make_storage(realm, id));
    // The browser's tabs and windows are the extension's own contexts' to ask about; a page's content script is not.
    if (kind != ContextKind::ContentScript) {
        if (grants_api(context_apis, "tabs"sv)) {
            auto tabs = make_host_api(realm, id, "tabs"sv);
            set_property(*tabs, "onActivated"sv, make_event(realm, id, ListenerKind::TabsOnActivated, 0));
            set_property(*tabs, "onUpdated"sv, make_event(realm, id, ListenerKind::TabsOnUpdated, 0));
            set_property(*tabs, "onRemoved"sv, make_event(realm, id, ListenerKind::TabsOnRemoved, 0));
            set_property(*chrome, "tabs"sv, tabs);
        }
        if (grants_api(context_apis, "windows"sv)) {
            auto windows = make_host_api(realm, id, "windows"sv);
            set_property(*windows, "onFocusChanged"sv, make_event(realm, id, ListenerKind::WindowsOnFocusChanged, 0));
            set_property(*chrome, "windows"sv, windows);
        }
        // `chrome.action` is part of the extension API surface without an additional permission.
        auto action = make_host_api(realm, id, "action"sv);
        set_property(*action, "onClicked"sv, make_event(realm, id, ListenerKind::ActionOnClicked, 0));
        set_property(*chrome, "action"sv, action);
    }
    realm.global_object().define_direct_property("chrome"_utf16_fly_string, chrome,
                                                 JS::Attribute::Writable | JS::Attribute::Configurable |
                                                     JS::Attribute::Enumerable);
}

void deliver_channel(u64 context_id, u64 port, String const& name, bool is_one_shot, String const& message,
                     String const& sender) {
    auto* context = find_context(context_id);
    if (!context)
        return;
    if (is_one_shot)
        receive_one_shot(*context, context_id, port, message, sender);
    else
        receive_connection(*context, context_id, port, name, sender);
}

void deliver_message(u64 context_id, u64 port_id, String const& message) {
    auto* context = find_context(context_id);
    auto* port = context ? find_port(*context, port_id) : nullptr;
    if (!port)
        return;
    auto& vm = JS::VM::the();
    Web::HTML::TemporaryExecutionContext execution_context(*context->realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    auto value = deserialize(vm, message);
    if (value.is_error())
        return;
    if (port->is_sender && port->is_one_shot) {
        complete_request(*context, *port, value.value(), DisconnectReason::Closed, {});
        return;
    }
    // A connection's message goes to the port's own listeners, with the port object as the second argument.
    Array<JS::Value, 2> arguments{value.value(), port->object ? JS::Value(port->object.ptr()) : JS::js_undefined()};
    call_listeners(*context, port->on_message, arguments.span());
}

void disconnect_port(u64 context_id, u64 port_id, DisconnectReason reason, String const& error) {
    auto* context = find_context(context_id);
    auto* port = context ? find_port(*context, port_id) : nullptr;
    if (!port)
        return;
    if (port->is_sender && port->is_one_shot) {
        complete_request(*context, *port, {}, reason, error);
        return;
    }
    // A request this context was answering, or a connection: the other end is gone. Its listeners hear of it, with the
    // reason as `lastError` where Chrome sets one.
    auto listeners = port->on_disconnect;
    auto object = port->object;
    auto& vm = JS::VM::the();
    context->ports.remove(port_id);
    if (listeners.is_empty())
        return;
    auto text = reason == DisconnectReason::Closed || reason == DisconnectReason::NoResponse
                    ? String{}
                    : error_text(reason, error);
    Web::HTML::TemporaryExecutionContext execution_context(*context->realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    if (!text.is_empty()) {
        auto object = plain_object(*context->realm);
        set_property(*object, "message"sv, js_string(vm, text));
        context->last_error = GC::make_root(object);
        context->has_last_error = true;
    }
    Array<JS::Value, 1> arguments{object ? JS::Value(object.ptr()) : JS::js_undefined()};
    call_listeners(*context, listeners, arguments.span());
    context->has_last_error = false;
    context->last_error = GC::Root<JS::Object>{};
}

void deliver_storage_response(u64 context_id, u64 request, String const& response) {
    auto* context = find_context(context_id);
    auto found = context ? context->storage_calls.take(request) : Optional<NonnullOwnPtr<StorageCall>>{};
    if (!found.has_value())
        return;
    auto& call = **found;
    auto& vm = JS::VM::the();
    Web::HTML::TemporaryExecutionContext execution_context(*context->realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    auto parsed = JsonValue::from_string(response);
    Optional<String> error;
    JS::Value result = JS::js_undefined();
    if (parsed.is_error() || !parsed.value().is_object()) {
        error = "Storage answered unreadably."_string;
    } else if (auto message = parsed.value().as_object().get_string("error"sv); message.has_value()) {
        error = *message;
    } else if (call.has_result) {
        auto value = deserialize(vm, parsed.value().as_object().get("ok"sv).value_or(JsonValue{}).serialized());
        if (!value.is_error())
            result = value.value();
    }
    if (call.callback) {
        if (error.has_value() || !call.has_result)
            call_with_last_error(*context, *call.callback, error, {});
        else
            call_with_last_error(*context, *call.callback, {}, {&result, 1});
    } else if (error.has_value()) {
        auto rejection = JS::Error::create(*context->realm, Utf16String::from_utf8(*error));
        (void)JS::call(vm, JS::Value(call.reject.ptr()), JS::js_undefined(), rejection);
    } else {
        (void)JS::call(vm, JS::Value(call.resolve.ptr()), JS::js_undefined(), result);
    }
}

void deliver_storage_changed(u64 context_id, String const& area, String const& changes) {
    auto* context = find_context(context_id);
    if (!context || (area != "local"sv && area != "session"sv))
        return;
    auto& vm = JS::VM::the();
    Web::HTML::TemporaryExecutionContext execution_context(*context->realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    // Each event gets its own copy, so a listener's change to it is not seen by the next.
    auto first = deserialize(vm, changes);
    auto second = deserialize(vm, changes);
    if (first.is_error() || second.is_error())
        return;
    auto area_event = area == "local"sv ? ListenerKind::LocalOnChanged : ListenerKind::SessionOnChanged;
    auto index = [](ListenerKind kind) {
        return static_cast<size_t>(kind) - static_cast<size_t>(ListenerKind::StorageOnChanged);
    };
    JS::Value changed = first.value();
    call_listeners(*context, context->storage_listeners[index(area_event)], {&changed, 1});
    Array<JS::Value, 2> arguments{second.value(), js_string(vm, area)};
    call_listeners(*context, context->storage_listeners[index(ListenerKind::StorageOnChanged)], arguments.span());
}

void end_context(u64 context_id) {
    if (contexts().remove(context_id) && g_worker_context == context_id)
        g_worker_context = 0;
}

void dispatch_runtime_event(u64 context_id, RuntimeEvent event, String const& payload) {
    auto* context = find_context(context_id);
    if (!context)
        return;
    auto& vm = JS::VM::the();
    Web::HTML::TemporaryExecutionContext execution_context(*context->realm,
                                                           Web::HTML::TemporaryExecutionContext::CallbacksEnabled::Yes);
    if (event == RuntimeEvent::Startup) {
        call_listeners(*context, context->runtime_listeners[static_cast<size_t>(ListenerKind::RuntimeOnStartup)], {});
        return;
    }
    auto details = deserialize(vm, payload);
    if (details.is_error())
        return;
    Array<JS::Value, 1> arguments{details.value()};
    if (event == RuntimeEvent::ActionClicked) {
        call_listeners(*context, context->runtime_listeners[static_cast<size_t>(ListenerKind::ActionOnClicked)],
                       arguments.span());
        return;
    }
    Optional<ListenerKind> browser_kind;
    switch (event) {
    case RuntimeEvent::TabsActivated:
        browser_kind = ListenerKind::TabsOnActivated;
        break;
    case RuntimeEvent::TabsUpdated:
        browser_kind = ListenerKind::TabsOnUpdated;
        break;
    case RuntimeEvent::TabsRemoved:
        browser_kind = ListenerKind::TabsOnRemoved;
        break;
    case RuntimeEvent::WindowsFocusChanged:
        browser_kind = ListenerKind::WindowsOnFocusChanged;
        break;
    default:
        break;
    }
    if (browser_kind.has_value()) {
        if (!is<JS::Array>(details.value().as_object()))
            return;
        auto const& args = static_cast<JS::Array const&>(details.value().as_object());
        auto length = JS::length_of_array_like(vm, args);
        if (length.is_error() || length.value() > 3)
            return;
        Vector<JS::Value> arguments;
        for (size_t index = 0; index < length.value(); ++index) {
            auto argument = args.get(JS::PropertyKey{static_cast<u32>(index)});
            if (argument.is_error())
                return;
            arguments.append(argument.value());
        }
        call_listeners(*context, context->runtime_listeners[static_cast<size_t>(*browser_kind)], arguments.span());
        return;
    }
    call_listeners(*context, context->runtime_listeners[static_cast<size_t>(ListenerKind::RuntimeOnInstalled)],
                   arguments.span());
}

void end_all_contexts() {
    contexts().clear();
    g_worker_context = 0;
}

u64 worker_context_id() {
    return g_worker_context;
}

String context_diagnostics() {
    JsonArray list;
    for (auto const& entry : contexts()) {
        JsonObject object;
        object.set("id"sv, entry.key);
        object.set("extension"sv, entry.value->opening.extension);
        object.set("kind"sv, static_cast<u64>(entry.value->kind));
        object.set("ports"sv, static_cast<u64>(entry.value->ports.size()));
        list.must_append(move(object));
    }
    JsonObject report;
    report.set("contexts"sv, move(list));
    return report.serialized();
}

} // namespace Elaris::Extensions
