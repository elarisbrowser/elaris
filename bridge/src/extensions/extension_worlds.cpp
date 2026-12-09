#include "extension_worlds.h"

#include <AK/Debug.h>
#include <AK/HashMap.h>
#include <AK/HashTable.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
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
#include <LibWeb/HTML/WindowOrWorkerGlobalScope.h>
#include <LibWeb/HTML/WindowProxy.h>
#include <LibWeb/Page/Page.h>

#include "chrome_api.h"
#include "extension_probe.h"
#include "extension_support.h"
#include "realm_revocation.h"

namespace Elaris::Extensions {

namespace {

// Extension IDs are 32 letters from a to p, as the browser derives them.
constexpr size_t extension_id_length = 32;
constexpr size_t max_scripts_per_request = 64;
constexpr size_t max_script_bytes = 8 * 1024 * 1024;

struct World {
    AK_ALLOC_WITH_KMALLOC;

    GC::Weak<Web::Page> page;
    GC::Root<Web::HTML::Window> window;
    String extension;
    GC::Root<Web::Bindings::WrapperWorld> wrapper_world;
    NonnullOwnPtr<JS::ExecutionContext> execution_context;
    GC::Root<JS::Realm> realm;
    bool revoked{false};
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

// The wrapper worlds of revoked extension worlds. The engine refuses to enter any function of a realm in one (see
// `is_realm_revoked`), however the work was scheduled, and nothing in the world's own JavaScript takes part, so
// nothing the extension's scripts did can undo or outlive it. A revoked world is not detached at once: the engine still
// wraps the arguments of a callback it is about to refuse, in the realm of that callback, and detached worlds refuse
// to wrap. It is detached with the document it belongs to (`prune_worlds`).
HashTable<Web::Bindings::WrapperWorld const*>& revoked_wrapper_worlds() {
    static auto& worlds = *new HashTable<Web::Bindings::WrapperWorld const*>;
    return worlds;
}

void release(NonnullOwnPtr<World> world) {
    revoked_wrapper_worlds().remove(world->wrapper_world.ptr());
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
    for (auto& world : worlds()) {
        if (world->extension == extension) {
            world->revoked = true;
            revoked_wrapper_worlds().set(world->wrapper_world.ptr());
            // The engine already refuses the timers' callbacks. Dropping them stops a repeating one from waking the
            // renderer for as long as the page lives.
            Web::HTML::relevant_window_or_worker_global_scope(*world->window).clear_timers_of_realm(*world->realm);
        }
    }
}

struct Script {
    String name;
    String source;
};

World* find_world(StringView extension, Web::HTML::Window const& window) {
    for (auto& world : worlds()) {
        if (world->extension == extension && !world->revoked && world->window.ptr() == &window)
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
ErrorOr<World*> create_world(Web::Page& page, Web::HTML::Window& window, StringView extension, u64 generation,
                             u64 context_id, String const& manifest, String const& apis) {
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
    });

    // The world has `chrome` before any of its scripts run. The context was made by the browser process when it planned
    // this run, so the world speaks as that context and as nothing else.
    install_chrome(realm, ContextKind::ContentScript,
                   ContextOpening{.context_id = context_id,
                                  .generation = generation,
                                  .extension = TRY(String::from_utf8(extension)),
                                  .manifest = manifest,
                                  .apis = apis},
                   page_transport());

    auto* raw = world.ptr();
    worlds().append(move(world));
    return raw;
}

ErrorOr<void> run_checked(Web::Page& page, Web::HTML::CrossProcessId document_id, StringView extension, u64 generation,
                          u64 context_id, String const& manifest, String const& apis, Vector<String> const& names,
                          Vector<String> const& sources) {
    if (!is_valid_extension_id(extension))
        return Error::from_string_literal("not a valid extension ID");
    if (context_id == 0)
        return Error::from_string_literal("the browser process made no context for this run");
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
        world = TRY(create_world(page, *window, extension, generation, context_id, manifest, apis));

    for (size_t index = 0; index < sources.size(); ++index) {
        if (auto result = run_script_in(*world, names[index], sources[index]); result.is_error())
            dbgln("Elaris extensions: {} in {}: {}", extension, names[index], result.error());
    }
    return {};
}

} // namespace

void run_scripts(Web::Page& page, Web::HTML::CrossProcessId document_id, StringView extension, u64 generation,
                 u64 context_id, String const& manifest, String const& apis, Vector<String> const& names,
                 Vector<String> const& sources) {
    // A request that does not hold is dropped without an answer: the browser has no use for one, and a renderer that
    // is told why could be used to probe which extensions and documents exist.
    (void)run_checked(page, document_id, extension, generation, context_id, manifest, apis, names, sources);
}

String diagnostics() {
    JsonArray entries;
    for (auto const& world : worlds()) {
        JsonObject entry;
        entry.set("extension"sv, world->extension);
        entry.set("revoked"sv, world->revoked);
        entry.set(
            "timers"sv,
            Web::HTML::relevant_window_or_worker_global_scope(*world->window).count_timers_of_realm(*world->realm));
        entries.must_append(move(entry));
    }
    JsonObject report;
    report.set("worlds"sv, move(entries));
    return report.serialized();
}

void install_revocation_gate() {
    JS::set_realm_revocation_check(is_realm_revoked);
}

void revoke(StringView extension, u64 floor) {
    if (is_valid_extension_id(extension))
        revoke_extension(extension, floor);
}

bool is_realm_revoked(JS::Realm const& realm) {
    if (!realm.host_defined())
        return false;
    auto const& world = Web::Bindings::host_defined_of(realm).wrapper_world;
    return world->type() == Web::Bindings::WrapperWorld::Type::Extension &&
           revoked_wrapper_worlds().contains(world.ptr());
}

} // namespace Elaris::Extensions
