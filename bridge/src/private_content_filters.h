#pragma once

#include <AK/ByteString.h>
#include <AK/Error.h>
#include <AK/HashTable.h>
#include <AK/Optional.h>
#include <AK/String.h>

#include <LibCore/AnonymousBuffer.h>
#include <LibWebView/Settings.h>

namespace WebView {
class WebContentClient;
}

namespace Elaris {

// Content blocker rules for private windows only. They stay in memory: Ladybird's own custom filters are saved with the
// profile and reach every window.
//
// A renderer holds one rule set and each send replaces it, so private renderers get the usual lists and custom filters
// with these rules added. Ladybird knows nothing of them and sends the usual set to every renderer when that changes,
// after which the private set is built and sent again.
class PrivateContentFilters final : public WebView::SettingsObserver {
  public:
    // Replaces the rules. On an error nothing was sent, and private windows keep the rules they had.
    ErrorOr<void> set_rules(String rules);
    // Drops the rules, also from a private page that is still open.
    void end_session();
    // Called for each page of a private view before it loads anything.
    void send_to(WebView::WebContentClient&);
    // Ladybird reports content blocking changes on each view, also when only a request was blocked.
    void content_blocking_changed();

  private:
    void clear();
    void content_blocker_settings_changed() override;
    void rebuild();
    void send(Core::AnonymousBuffer);

    String m_rules;
    Optional<Core::AnonymousBuffer> m_buffer;
    // The list files m_buffer was built from. Empty when Ladybird may still send a set that replaces it.
    ByteString m_built_from;
    // The renderers that were sent m_buffer.
    HashTable<u64> m_sent_to;
};

} // namespace Elaris
