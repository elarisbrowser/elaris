#include "chrome_api.h"

#include <AK/HashMap.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/Vector.h>

#include <LibGC/Heap.h>
#include <LibGC/Root.h>
#include <LibJS/Runtime/AbstractOperations.h>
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
    PortOnMessage,
    PortOnDisconnect,
};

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

struct Context {
    AK_ALLOC_WITH_KMALLOC;
    ContextKind kind{ContextKind::ContentScript};
    ContextOpening opening;
    ContextTransport* transport{nullptr};
    GC::Root<JS::Realm> realm;
    u64 next_port{0};
    HashMap<u64, NonnullOwnPtr<Port>> ports;
    Listeners runtime_listeners[4];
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
    case ListenerKind::PortOnMessage:
        return "runtime.Port.onMessage"sv;
    case ListenerKind::PortOnDisconnect:
        return "runtime.Port.onDisconnect"sv;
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
    return js_string(vm, MUST(String::formatted("chrome-extension://{}/{}", context->opening.extension, view)));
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

} // namespace

void install_chrome(JS::Realm& realm, ContextKind kind, ContextOpening opening, ContextTransport* transport) {
    auto id = opening.context_id;
    VERIFY(id != 0);
    auto context = make<Context>();
    context->kind = kind;
    context->opening = move(opening);
    context->transport = transport;
    context->realm = GC::make_root(realm);
    auto const extension = context->opening.extension;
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
