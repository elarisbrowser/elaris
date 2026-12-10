#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/Optional.h>
#include <AK/StringView.h>
#include <AK/Utf16String.h>
#include <AK/Vector.h>

#include <LibHTTP/Header.h>
#include <LibURL/Origin.h>
#include <LibURL/URL.h>
#include <LibWebCommon/HTML/Scripting/EnvironmentId.h>

// The broker is built into LibWebView, whose symbols are hidden unless exported; the bridge installs the provider.
#define ELARIS_BROKER_API __attribute__((visibility("default")))

namespace Elaris::Extensions {

struct BrokeredResource {
    Vector<HTTP::Header> headers;
    ByteBuffer body;
};

// One request for a package file, as the browser process knows it.
struct ResourceAsk {
    URL::URL url;
    // The origin of the document that is asking, from the browser process's own record of it. None is the user: a typed
    // URL, a bookmark, a navigation the browser UI started.
    Optional<URL::Origin> initiator;
    // Whether the document being loaded into belongs to a private window.
    bool is_private{false};
    // Whether every extension document gets a process of its own. Without that, an extension page would share a process
    // with websites, so none is served.
    bool processes_are_isolated{false};
};

// Decides what a renderer gets for a `chrome-extension:` URL. A refusal and a missing file look the same to the
// renderer: no value.
using ResourceProvider = Function<Optional<BrokeredResource>(ResourceAsk const&)>;

// Installed by the browser process when the experimental extension runtime is on. With no provider, every request is
// refused, so the scheme serves nothing unless the runtime is enabled.
ELARIS_BROKER_API void set_resource_provider(ResourceProvider);

ELARIS_BROKER_API Optional<BrokeredResource> provide_resource(ResourceAsk const&);

// What the browser process itself knows about who started a navigation. A renderer reports that, so it cannot be
// believed. `prepare_navigation` is only for navigations the browser UI starts, and it is followed at once by
// `begin_navigation`, which is where every navigation of a navigable starts: it keeps a record for the navigable only
// if the navigation was prepared by the UI, and drops the previous record in any case, so a navigation another party
// starts later, or one that replaces it, never finds it. The load that the record is for uses it up.
ELARIS_BROKER_API void note_prepared_browser_navigation(Utf16String const& navigation_id);
ELARIS_BROKER_API bool take_prepared_browser_navigation(Utf16String const& navigation_id);
ELARIS_BROKER_API void begin_navigation_record(uint64_t navigable_namespace, uint64_t navigable, URL::URL const&,
                                               bool started_by_browser);
ELARIS_BROKER_API bool take_browser_navigation(uint64_t navigable_namespace, uint64_t navigable, URL::URL const&);

// An extension page is served by the browser process and committed later, and a revocation can land between the two.
// The broker counts revocations per extension, notes the count a page was served under, and the commit asks whether it
// is still current. A page with no record of being served is refused too, so the check fails closed.
ELARIS_BROKER_API void note_extension_revoked(StringView extension_id);
ELARIS_BROKER_API uint64_t extension_revocation_epoch(StringView extension_id);
ELARIS_BROKER_API void note_extension_page_served(uint64_t navigable_namespace, uint64_t navigable, URL::URL const&,
                                                  StringView extension_id, uint64_t epoch);
// True once, if the page was served and the extension has not been revoked since.
ELARIS_BROKER_API bool take_current_extension_page(uint64_t navigable_namespace, uint64_t navigable, URL::URL const&,
                                                   StringView extension_id);

// Test-only. What a probed renderer reported (see extension_probe.h in the renderer), delivered to the host that asked.
// Nothing the renderer says in it is trusted by the browser process; only a test reads it.
using ProbeResultSink = Function<void(uint64_t probe_id, String const& report, Web::HTML::EnvironmentId const&)>;
ELARIS_BROKER_API void set_probe_result_sink(ProbeResultSink);
ELARIS_BROKER_API void deliver_probe_result(uint64_t probe_id, String const& report, Web::HTML::EnvironmentId const&);

} // namespace Elaris::Extensions
