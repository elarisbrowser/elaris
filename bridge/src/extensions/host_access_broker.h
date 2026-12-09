#pragma once

#include <AK/HashMap.h>
#include <AK/String.h>
#include <AK/Vector.h>

#include <LibWebView/Export.h>

namespace WebView {
class WebContentClient;
}

namespace Elaris::Extensions {

// The browser process's record of which hosts each extension's own pages and worker may read without CORS (see
// extensions/host_access.h in the renderer). The host is the only source: it is told by the embedder what the user has
// granted, and passes it on to the processes pinned to that extension, and to no other process. A website's renderer
// never learns what any extension may reach.
class WEBVIEW_API HostAccessBroker {
  public:
    static HostAccessBroker& the();

    // Replaces the extension's grants and sends them to the processes pinned to it. A newer generation replaces an
    // older; an older one is a late message and is ignored.
    void set(String const& extension, u64 generation, Vector<String> patterns);
    // The extension was revoked. Its processes are told by the revocation itself.
    void forget(String const& extension);
    // A process was just pinned to an extension (or its worker started): tells it what the extension holds.
    void send_to(WebView::WebContentClient&) const;

  private:
    struct Grants {
        u64 generation{0};
        Vector<String> patterns;
    };
    HashMap<String, Grants> m_grants;
};

} // namespace Elaris::Extensions
