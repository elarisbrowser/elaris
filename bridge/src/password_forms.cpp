#include "password_forms.h"

#include <utility>

namespace Elaris {

using namespace WebView;

static std::string to_std_string(String const& text) {
    auto bytes = text.bytes_as_string_view();
    return {bytes.characters_without_null_termination(), bytes.length()};
}

PasswordForms::PasswordForms(ViewImplementation& view, PublishSubmitted submitted, PublishFocus focus)
    : m_view(view), m_submitted(std::move(submitted)), m_focus(std::move(focus)) {
    view.on_login_form_submitted = [this](String origin, String username, String password, String current_password) {
        if (is_private() || !m_submitted)
            return;
        auto origin_text = to_std_string(origin);
        auto username_text = to_std_string(username);
        auto password_text = to_std_string(password);
        auto current_password_text = to_std_string(current_password);
        m_submitted(origin_text, username_text, password_text, current_password_text);
        wipe(username_text);
        wipe(password_text);
        wipe(current_password_text);
    };
    view.on_login_field_focus = [this](Optional<String> origin, Gfx::IntRect rect, u8 kind) {
        if (is_private() || !m_focus)
            return;
        if (!origin.has_value() || kind == 0) {
            m_focus({}, {}, 0);
            return;
        }
        m_focus(to_std_string(*origin), rect, kind);
    };
}

PasswordForms::~PasswordForms() {
    m_view.on_login_form_submitted = nullptr;
    m_view.on_login_field_focus = nullptr;
}

bool PasswordForms::fill(String origin, Utf16String username, Utf16String password, bool focused_only) {
    if (is_private())
        return false;
    m_view.fill_login_form(std::move(origin), std::move(username), std::move(password), focused_only);
    return true;
}

void PasswordForms::wipe(std::string& text) {
    // NB: Through a volatile pointer, so the compiler cannot drop the writes to a string about to go away.
    auto volatile* bytes = text.data();
    for (size_t index = 0; index < text.size(); ++index)
        bytes[index] = 0;
    text.clear();
}

bool PasswordForms::is_private() const {
    return m_view.is_private() == IsPrivate::Yes;
}

} // namespace Elaris
