use crate::engine_api::*;
use crate::passwords::Secret;
use elaris_core::permissions::PermissionStore;

impl SubmittedLogin {
    /// Reads a submitted login from the bridge's parts. `None` unless the origin is http(s), the
    /// password is non-empty and valid UTF-8. An empty or invalid current password is none.
    #[must_use]
    pub fn from_parts(
        origin: &str,
        username: &str,
        password: &[u8],
        current_password: &[u8],
    ) -> Option<Self> {
        let password = std::str::from_utf8(password)
            .ok()
            .filter(|p| !p.is_empty())?;
        let current_password = std::str::from_utf8(current_password)
            .ok()
            .filter(|p| !p.is_empty() && *p != password)
            .map(|p| Secret::new(p.to_owned()));
        Some(Self {
            origin: PermissionStore::origin(origin)?,
            username: username.to_owned(),
            password: Secret::new(password.to_owned()),
            current_password,
        })
    }
}

impl LoginField {
    /// Reads a login-field event: `Some(None)` when the field is gone, `Some(Some(_))` for a
    /// username or password field, `None` for an unknown kind or an origin that is not http(s).
    #[must_use]
    pub fn from_parts(origin: &str, value: i32, rect: [i32; 4]) -> Option<Option<Self>> {
        let kind = match value {
            0 => return Some(None),
            1 => LoginFieldKind::Username,
            2 => LoginFieldKind::Password,
            _ => return None,
        };
        Some(Some(Self {
            origin: PermissionStore::origin(origin)?,
            kind,
            rect,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_normalise_origin() {
        let login = SubmittedLogin::from_parts("HTTPS://A.Example:443", "ada", b"pw", b"").unwrap();
        assert_eq!(login.origin, "https://a.example");
        assert_eq!(login.username, "ada");
        assert_eq!(login.password.expose(), "pw");
        assert!(login.current_password.is_none());
        let field = LoginField::from_parts("HTTP://A.Example:80", 1, [1, 2, 3, 4])
            .unwrap()
            .unwrap();
        assert_eq!(field.origin, "http://a.example");
        assert_eq!(field.kind, LoginFieldKind::Username);
        assert_eq!(field.rect, [1, 2, 3, 4]);
    }

    #[test]
    fn parts_reject_file_and_opaque() {
        for origin in ["file:///x", "null", ""] {
            assert!(SubmittedLogin::from_parts(origin, "ada", b"pw", b"").is_none());
            assert!(LoginField::from_parts(origin, 2, [0; 4]).is_none());
        }
    }

    #[test]
    fn parts_reject_empty_password() {
        assert!(SubmittedLogin::from_parts("https://a.example", "ada", b"", b"").is_none());
        assert!(
            SubmittedLogin::from_parts("https://a.example", "ada", &[0xff, 0xfe], b"").is_none()
        );
    }

    #[test]
    fn parts_keep_a_changed_current_password() {
        let login = SubmittedLogin::from_parts("https://a.example", "", b"new", b"old").unwrap();
        assert_eq!(login.current_password.unwrap().expose(), "old");
        let same = SubmittedLogin::from_parts("https://a.example", "", b"new", b"new").unwrap();
        assert!(same.current_password.is_none());
        let invalid = SubmittedLogin::from_parts("https://a.example", "", b"new", &[0xff]).unwrap();
        assert!(invalid.current_password.is_none());
    }

    #[test]
    fn field_value_zero_is_gone() {
        assert_eq!(LoginField::from_parts("", 0, [0; 4]), Some(None));
        assert_eq!(
            LoginField::from_parts("https://a.example", 0, [5; 4]),
            Some(None)
        );
    }

    #[test]
    fn field_unknown_kind_is_rejected() {
        assert!(LoginField::from_parts("https://a.example", 3, [0; 4]).is_none());
        assert!(LoginField::from_parts("https://a.example", -1, [0; 4]).is_none());
    }

    #[test]
    fn submitted_login_debug_is_redacted() {
        let login =
            SubmittedLogin::from_parts("https://a.example", "ada", b"hunter2", b"old1").unwrap();
        let text = format!("{login:?}");
        assert!(
            !text.contains("hunter2") && !text.contains("ada") && !text.contains("old1"),
            "{text}"
        );
    }
}
