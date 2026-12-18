#pragma once

#include <AK/String.h>
#include <AK/Types.h>

#include <LibGfx/Rect.h>
#include <LibWebView/ViewImplementation.h>

#include <functional>
#include <string>

namespace Elaris {

// Carries the password manager's part of a page between Ladybird's engine and the host.
//
// The engine tells a view of a login form that is submitted with a password, and of a login field that takes or loses
// the focus, only for the top-level document of an HTTP(S) origin that the view shows; the browser process has checked
// that document itself. The host is told nothing of a private view, and cannot fill one.
//
// The bridge's own copies of a submitted login are wiped once the host has been told. The engine's are not: they are
// ordinary strings that its IPC and DOM keep, as they keep what the user typed.
class PasswordForms {
  public:
    // A login form was submitted: its origin, username (empty when the form has no username field) and password.
    using PublishSubmitted =
        std::function<void(std::string const& origin, std::string const& username, std::string const& password)>;
    // A login field took the focus, at the rect in device pixels in the view's viewport, kind 1 for a username field
    // and 2 for a password field; or it lost the focus, with an empty origin, an empty rect and kind 0.
    using PublishFocus = std::function<void(std::string const& origin, Gfx::IntRect rect, u8 kind)>;

    // Installs the engine's callbacks on `view`, which must outlive this.
    PasswordForms(WebView::ViewImplementation& view, PublishSubmitted, PublishFocus);
    // Takes the engine's callbacks off the view.
    ~PasswordForms();
    PasswordForms(PasswordForms const&) = delete;
    PasswordForms& operator=(PasswordForms const&) = delete;

    // Puts a login the user chose into the focused login form, or into the first login form when no login field has
    // the focus, if the focus is still in a top-level document of `origin`. Answers false for a private view, which is
    // never filled.
    bool fill(String origin, Utf16String username, Utf16String password);

    // Overwrites the bytes of a string that held a secret.
    static void wipe(std::string&);

  private:
    bool is_private() const;

    WebView::ViewImplementation& m_view;
    PublishSubmitted m_submitted;
    PublishFocus m_focus;
};

} // namespace Elaris
