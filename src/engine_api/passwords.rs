//! Login forms a page showed or submitted. Plain data; the adapter decodes the engine's events.

use crate::passwords::Secret;
use std::fmt;

/// A login form the person submitted: the document's origin and the typed credentials.
#[derive(Clone, PartialEq)]
pub struct SubmittedLogin {
    pub origin: String,
    pub username: String,
    pub password: Secret,
    /// In a form that changes a password, the current one, which tells which saved login changes
    /// when the form has no username.
    pub current_password: Option<Secret>,
}

impl fmt::Debug for SubmittedLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmittedLogin")
            .field("origin", &self.origin)
            .field("username", &"[redacted]")
            .field("password", &"[redacted]")
            .field("current_password", &"[redacted]")
            .finish()
    }
}

/// Which credential a focused login field takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginFieldKind {
    Username,
    Password,
}

/// The focused login field: its document's origin and its box in device pixels, relative to the
/// view's viewport as `[x, y, width, height]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginField {
    pub origin: String,
    pub kind: LoginFieldKind,
    pub rect: [i32; 4],
}
