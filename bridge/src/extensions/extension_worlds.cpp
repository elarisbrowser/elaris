#include "extension_worlds.h"
#include "realm_revocation.h"

#include <AK/Debug.h>
#include <AK/HashMap.h>
#include <AK/OwnPtr.h>
#include <AK/Vector.h>

#include <LibGC/Root.h>
#include <LibGC/Weak.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Script.h>
#include <LibWeb/Bindings/HostDefined.h>
#include <LibWeb/Bindings/Intrinsics.h>
#include <LibWeb/Bindings/MainThreadVM.h>
#include <LibWeb/Bindings/Wrappable.h>
#include <LibWeb/Bindings/WrapperWorld.h>
#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/BrowsingContext.h>
#include <LibWeb/HTML/LocalTraversableNavigable.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/WindowProxy.h>
#include <LibWeb/Page/Page.h>

namespace Elaris::Extensions {

namespace {

// Extension IDs are 32 letters from a to p, as the browser derives them.
constexpr size_t extension_id_length = 32;
constexpr size_t max_scripts_per_request = 64;
constexpr size_t max_script_bytes = 8 * 1024 * 1024;

// Runs first in every new world and returns its revoke function. It records what the extension's scripts register
// so revoking can take it all back, and it gates the callbacks it wraps so one that is already queued does nothing
// once revoked. What it does not reach (see docs/extensions/architecture.md): promise continuations, `on*` handler
// properties, timers given a string, and observers other than MutationObserver.
constexpr StringView bootstrap_source = R"JS(
(function () {
    "use strict";
    let revoked = false;
    const live = (callback) => function (...args) {
        return revoked ? undefined : callback.apply(this, args);
    };

    const targetProto = EventTarget.prototype;
    const add = targetProto.addEventListener;
    const remove = targetProto.removeEventListener;
    const registrations = [];
    const wrappers = new WeakMap();
    const captureOf = (options) => typeof options === "object" && options !== null ? !!options.capture : !!options;
    const wrap = (listener) => {
        if (typeof listener === "function")
            return live(listener);
        if (listener && typeof listener.handleEvent === "function")
            return { handleEvent: live((event) => listener.handleEvent(event)) };
        return listener;
    };
    targetProto.addEventListener = function (type, listener, options) {
        if (listener === null || listener === undefined)
            return add.call(this, type, listener, options);
        const key = type + "|" + captureOf(options);
        let perTarget = wrappers.get(this);
        if (!perTarget)
            wrappers.set(this, perTarget = new Map());
        let perKey = perTarget.get(key);
        if (!perKey)
            perTarget.set(key, perKey = new WeakMap());
        // One wrapper per target, type, capture and listener, so the engine's own duplicate check, `once` and
        // `signal` keep working: after a `once` listener fires, adding it again adds it again.
        let wrapped = perKey.get(listener);
        if (wrapped === undefined) {
            wrapped = wrap(listener);
            perKey.set(listener, wrapped);
            registrations.push([this, type, wrapped, options]);
        }
        return add.call(this, type, wrapped, options);
    };
    targetProto.removeEventListener = function (type, listener, options) {
        const perKey = wrappers.get(this)?.get(type + "|" + captureOf(options));
        const wrapped = perKey?.get(listener);
        if (wrapped === undefined)
            return remove.call(this, type, listener, options);
        return remove.call(this, type, wrapped, options);
    };

    const timers = new Set();
    const timer = (set, clear, repeats) => (callback, delay, ...args) => {
        // A string would be compiled and run later, outside anything revocation can reach.
        if (typeof callback !== "function")
            throw new TypeError("extension timers need a function");
        const id = set(live(function (...inner) {
            if (!repeats)
                timers.delete(entry);
            return callback.apply(this, inner);
        }), delay, ...args);
        const entry = [id, clear];
        timers.add(entry);
        return id;
    };
    const untrack = (clear) => (id) => {
        for (const entry of timers)
            if (entry[0] === id && entry[1] === clear)
                timers.delete(entry);
        return clear(id);
    };
    const nativeSetTimeout = globalThis.setTimeout.bind(globalThis);
    const nativeClearTimeout = globalThis.clearTimeout.bind(globalThis);
    const nativeSetInterval = globalThis.setInterval.bind(globalThis);
    const nativeClearInterval = globalThis.clearInterval.bind(globalThis);
    globalThis.setTimeout = timer(nativeSetTimeout, nativeClearTimeout, false);
    globalThis.clearTimeout = untrack(nativeClearTimeout);
    globalThis.setInterval = timer(nativeSetInterval, nativeClearInterval, true);
    globalThis.clearInterval = untrack(nativeClearInterval);

    const nativeFrame = globalThis.requestAnimationFrame.bind(globalThis);
    globalThis.requestAnimationFrame = (callback) => nativeFrame(live(callback));
    const nativeMicrotask = globalThis.queueMicrotask.bind(globalThis);
    globalThis.queueMicrotask = (callback) => nativeMicrotask(live(callback));

    const observers = new Set();
    const NativeMutationObserver = globalThis.MutationObserver;
    globalThis.MutationObserver = class MutationObserver extends NativeMutationObserver {
        constructor(callback) {
            super(live(callback));
            observers.add(this);
        }
    };

    return function revoke() {
        revoked = true;
        for (const [target, type, wrapped, options] of registrations.splice(0))
            remove.call(target, type, wrapped, options);
        for (const [id, clear] of timers)
            clear(id);
        timers.clear();
        for (const observer of observers)
            observer.disconnect();
        observers.clear();
    };
})()
)JS"sv;

struct World {
    AK_ALLOC_WITH_KMALLOC;

    GC::Weak<Web::Page> page;
    GC::Root<Web::HTML::Window> window;
    String extension;
    GC::Root<Web::Bindings::WrapperWorld> wrapper_world;
    NonnullOwnPtr<JS::ExecutionContext> execution_context;
    GC::Root<JS::Realm> realm;
    GC::Root<JS::Object> revoke_function;
};

// Worlds live as long as their document is the active one. Nothing observes a document going away, so
// `prune_worlds()` drops worlds of documents that are no longer active whenever a request arrives.
Vector<NonnullOwnPtr<World>>& worlds() {
    static auto& worlds = *new Vector<NonnullOwnPtr<World>>;
    return worlds;
}

// The newest generation each extension has been revoked at. A request planned under an older generation was
// planned before the extension was disabled or removed, and must not run.
HashMap<String, u64>& revocation_floors() {
    static auto& floors = *new HashMap<String, u64>;
    return floors;
}

bool is_valid_extension_id(StringView id) {
    if (id.length() != extension_id_length)
        return false;
    for (auto character : id) {
        if (character < 'a' || character > 'p')
            return false;
    }
    return true;
}

Web::HTML::Window* active_window(Web::Page& page) {
    // The top-level traversable can be remote while a cross-process navigation settles.
    if (!page.has_local_traversable())
        return nullptr;
    auto traversable = page.local_traversable();
    auto document = traversable->active_document();
    return document ? document->window().ptr() : nullptr;
}

void call_revoke(World& world) {
    auto& vm = Web::Bindings::main_thread_vm();
    vm.push_execution_context(*world.execution_context);
    auto result = JS::call(vm, JS::Value{world.revoke_function.ptr()}, JS::js_undefined());
    auto* popped = vm.pop_execution_context();
    VERIFY(popped == world.execution_context.ptr());
    if (result.is_error())
        dbgln("Elaris extensions: revoking {} failed", world.extension);
}

void release(NonnullOwnPtr<World> world) {
    call_revoke(*world);
    // A non-main world that held preserved wrappers must be detached before it is dropped.
    world->wrapper_world->detach();
}

void prune_worlds() {
    auto& all = worlds();
    for (size_t index = all.size(); index-- > 0;) {
        auto& world = *all[index];
        auto page = world.page.ptr();
        if (page && active_window(*page) == world.window.ptr())
            continue;
        release(all.take(index));
    }
}

void revoke_extension(StringView extension, u64 floor) {
    auto& current = revocation_floors().ensure(MUST(String::from_utf8(extension)), [] { return 0; });
    current = max(current, floor);
    auto& all = worlds();
    for (size_t index = all.size(); index-- > 0;) {
        if (all[index]->extension == extension)
            release(all.take(index));
    }
}

struct Script {
    String name;
    String source;
};

World* find_world(StringView extension, Web::HTML::Window const& window) {
    for (auto& world : worlds()) {
        if (world->extension == extension && world->window.ptr() == &window)
            return world.ptr();
    }
    return nullptr;
}

ErrorOr<void> run_script_in(World& world, StringView name, StringView source) {
    auto& vm = Web::Bindings::main_thread_vm();
    auto source_text = Utf16String::from_utf8(source);
    auto script_or_errors = JS::Script::parse(source_text, *world.realm, name);
    if (script_or_errors.is_error())
        return Error::from_string_literal("the script has a syntax error");

    vm.push_execution_context(*world.execution_context);
    auto result = vm.run(*script_or_errors.release_value());
    auto* popped = vm.pop_execution_context();
    VERIFY(popped == world.execution_context.ptr());
    if (result.is_error())
        return Error::from_string_literal("the script threw an exception");
    return {};
}

// Creates the world of `extension` over `window`, the same way a page's own realm wraps its Window, but with a
// WrapperWorld of type Extension. DOM objects are shared with the page; JavaScript objects are not.
ErrorOr<World*> create_world(Web::Page& page, Web::HTML::Window& window, StringView extension) {
    // From here on the engine refuses to enter functions of revoked extension realms.
    JS::set_realm_revocation_check(is_realm_revoked);

    auto& vm = Web::Bindings::main_thread_vm();
    auto& document = window.associated_document();
    auto browsing_context = document.browsing_context();
    if (!browsing_context)
        return Error::from_string_literal("the document has no browsing context");

    auto wrapper_world =
        GC::Heap::the().allocate<Web::Bindings::WrapperWorld>(Web::Bindings::WrapperWorld::Type::Extension);
    auto isolation_mode = document.relevant_settings_object().agent_cluster_cross_origin_isolation_mode();
    auto execution_context = Web::Bindings::create_a_new_javascript_realm(
        vm, isolation_mode,
        [&](JS::Realm& realm) -> GC::Ref<JS::Object> {
            return Web::Bindings::create_global_object_wrapper(realm, GC::Ref{window});
        },
        [&](JS::Realm& realm) -> GC::Ref<JS::Object> {
            return browsing_context->window_proxy_for(*wrapper_world, realm)->object();
        });

    auto& realm = *execution_context->realm();
    auto intrinsics = realm.create<Web::Bindings::Intrinsics>(realm);
    realm.set_host_defined(
        realm.heap().allocate<Web::Bindings::HostDefined>(intrinsics, *wrapper_world, window.principal_realm()));
    Web::Bindings::cache_global_object_wrapper(realm);
    if (Web::Bindings::initialize_window_web_interfaces(window, realm).is_error()) {
        wrapper_world->detach();
        return Error::from_string_literal("could not set up the world's web interfaces");
    }

    auto world = make<World>(World{
        .page = page,
        .window = GC::make_root(window),
        .extension = TRY(String::from_utf8(extension)),
        .wrapper_world = GC::make_root(*wrapper_world),
        .execution_context = move(execution_context),
        .realm = GC::make_root(realm),
        .revoke_function = {},
    });

    // The bootstrap's completion value is the function that revokes the world.
    auto script_or_errors =
        JS::Script::parse(Utf16String::from_utf8(bootstrap_source), *world->realm, "elaris-extension-bootstrap"sv);
    VERIFY(!script_or_errors.is_error());
    vm.push_execution_context(*world->execution_context);
    auto result = vm.run(*script_or_errors.release_value());
    auto* popped = vm.pop_execution_context();
    VERIFY(popped == world->execution_context.ptr());
    if (result.is_error() || !result.value().is_object()) {
        wrapper_world->detach();
        return Error::from_string_literal("could not start the world");
    }
    auto revoke_function = result.release_value();
    world->revoke_function = GC::make_root(revoke_function.as_object());

    auto* raw = world.ptr();
    worlds().append(move(world));
    return raw;
}

ErrorOr<void> run_checked(Web::Page& page, Web::HTML::CrossProcessId document_id, StringView extension,
                          u64 generation, Vector<String> const& names, Vector<String> const& sources) {
    if (!is_valid_extension_id(extension))
        return Error::from_string_literal("not a valid extension ID");
    if (sources.is_empty() || sources.size() > max_scripts_per_request || names.size() != sources.size())
        return Error::from_string_literal("the number of scripts is not valid");

    // A request planned before the extension was disabled or removed must not bring it back.
    if (auto floor = revocation_floors().get(extension); floor.has_value() && generation < *floor)
        return Error::from_string_literal("planned before the extension was revoked");

    prune_worlds();

    // Check every entry before running any, so a malformed one cannot leave the rest half-applied.
    for (auto const& source : sources) {
        if (source.bytes().size() > max_script_bytes)
            return Error::from_string_literal("a script is over the size limit");
    }

    // Only the active top-level document, and only the one the browser planned for. A document is named by its
    // cross-process ID, which no other document of the same URL shares.
    auto* window = active_window(page);
    if (!window)
        return Error::from_string_literal("there is no active document");
    if (window->associated_document().id() != document_id)
        return Error::from_string_literal("the document has moved on");

    auto* world = find_world(extension, *window);
    if (!world)
        world = TRY(create_world(page, *window, extension));

    for (size_t index = 0; index < sources.size(); ++index) {
        if (auto result = run_script_in(*world, names[index], sources[index]); result.is_error())
            dbgln("Elaris extensions: {} in {}: {}", extension, names[index], result.error());
    }
    return {};
}

} // namespace

void run_scripts(Web::Page& page, Web::HTML::CrossProcessId document_id, StringView extension, u64 generation,
                 Vector<String> const& names, Vector<String> const& sources) {
    // A request that does not hold is dropped without an answer: the browser has no use for one, and a renderer that
    // is told why could be used to probe which extensions and documents exist.
    (void)run_checked(page, document_id, extension, generation, names, sources);
}

void revoke(StringView extension, u64 floor) {
    if (is_valid_extension_id(extension))
        revoke_extension(extension, floor);
}

bool is_realm_revoked(JS::Realm const& realm) {
    // A realm created for an extension has the wrapper world of its extension, and a world is detached when
    // the extension is revoked. Realms of anything else are never revoked.
    if (!realm.host_defined())
        return false;
    auto const& world = Web::Bindings::host_defined_of(realm).wrapper_world;
    return world->type() == Web::Bindings::WrapperWorld::Type::Extension && world->is_detached();
}

} // namespace Elaris::Extensions
