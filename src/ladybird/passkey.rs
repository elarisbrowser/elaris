//! The steps of a WebAuthn ceremony that the engine asks the browser to show: which passkey or
//! authenticator to use, the touch of a security key (with a QR code for a phone), a PIN, or a
//! message. The bridge sends each step as JSON, described in `bridge/src/passkey/`.

use serde::Deserialize;

/// What the engine shows the user for a site's passkey ceremony, and where it is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeyPrompt {
    /// Names the step: an update to it has the same id, and the next step has another.
    pub request_id: u64,
    /// The site the ceremony is for.
    pub rp_id: String,
    pub step: PasskeyStep,
}

impl PasskeyPrompt {
    /// Reads a step from the bridge's JSON; `None` when it is not one this build knows.
    #[must_use]
    pub fn parse(request_id: u64, json: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Wire {
            rp_id: String,
            #[serde(flatten)]
            step: PasskeyStep,
        }
        let Wire { rp_id, step } = serde_json::from_str(json).ok()?;
        let valid = match &step {
            PasskeyStep::SecurityKey {
                qr_code: Some(code),
                ..
            } => code.is_square(),
            _ => true,
        };
        valid.then_some(Self {
            request_id,
            rp_id,
            step,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum PasskeyStep {
    /// Which passkey or authenticator to use. No options means the browser has no passkey for the
    /// site, which the user is told.
    Choice {
        choice: ChoiceKind,
        options: Vec<String>,
    },
    /// Connect and touch a security key. With a QR code, a phone can answer instead.
    SecurityKey {
        action: SecurityKeyAction,
        qr_code: Option<QrCode>,
        /// How far the ceremony is with a phone, when there is a QR code.
        phone: Option<PhoneState>,
    },
    /// A PIN of a security key or of the passkeys the browser keeps, at least `shortest` characters.
    Pin { reason: PinReason, shortest: usize },
    /// Why the ceremony cannot go on. The user reads it and closes it.
    Message { message: PasskeyMessage },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceKind {
    /// The accounts of the passkeys to sign in with.
    Account,
    /// The same, with a security key as the last option.
    AccountOrSecurityKey,
    /// The same, for a form control the user is in and can go on typing in.
    AccountForFormControl,
    /// The authenticators to create a passkey on.
    Authenticator,
    /// How to go on after the platform did not verify the user.
    OtherWaysToSignIn,
    OtherWaysToCreate,
    /// How to go on after the platform did not give the passkeys it has.
    PasskeysNotRead,
}

impl ChoiceKind {
    #[must_use]
    pub fn creates_passkey(self) -> bool {
        matches!(self, Self::Authenticator | Self::OtherWaysToCreate)
    }

    /// The options are ways to go on after a failure, not accounts.
    #[must_use]
    pub fn is_other_ways(self) -> bool {
        matches!(
            self,
            Self::OtherWaysToSignIn | Self::OtherWaysToCreate | Self::PasskeysNotRead
        )
    }

    /// The last option is a security key rather than an account.
    #[must_use]
    pub fn ends_with_security_key(self) -> bool {
        self == Self::AccountOrSecurityKey
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityKeyAction {
    SignIn,
    CreatePasskey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneState {
    /// The user can scan the QR code.
    ShowsQrCode,
    BluetoothIsOff,
    BluetoothIsNotAllowed,
    NoBluetooth,
    /// A phone scanned the code and the browser connects to it.
    Connecting,
    /// The phone has the request, and its user goes on there.
    WaitingForUser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinReason {
    SecurityKeyRequired,
    SecurityKeyWrong,
    /// A new PIN for the passkeys the browser keeps, typed twice.
    NewBrowserPin,
    BrowserPinRequired,
    BrowserPinWrong,
}

impl PinReason {
    #[must_use]
    pub fn is_security_key(self) -> bool {
        matches!(self, Self::SecurityKeyRequired | Self::SecurityKeyWrong)
    }

    #[must_use]
    pub fn is_new(self) -> bool {
        self == Self::NewBrowserPin
    }

    /// The user already gave a PIN that was not accepted.
    #[must_use]
    pub fn is_retry(self) -> bool {
        matches!(self, Self::SecurityKeyWrong | Self::BrowserPinWrong)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasskeyMessage {
    SecurityKeyHasNoPasskey,
    SecurityKeyAlreadyHasPasskey,
    SecurityKeyPinBlocked,
    SecurityKeyNotSupported,
    PhoneHasNoPasskey,
    PhoneAlreadyHasPasskey,
    PhoneNotSupported,
}

/// A QR code for a phone to scan: `modules` has a `1` for each dark module of the `size` by `size`
/// square and a `0` for each light one, row by row.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct QrCode {
    pub size: usize,
    modules: String,
}

impl QrCode {
    fn is_square(&self) -> bool {
        self.modules.len() == self.size * self.size
            && self
                .modules
                .bytes()
                .all(|module| matches!(module, b'0' | b'1'))
    }

    /// Whether the module in this column and row is dark.
    #[must_use]
    pub fn is_dark(&self, column: usize, row: usize) -> bool {
        column < self.size
            && row < self.size
            && self.modules.as_bytes()[row * self.size + column] == b'1'
    }
}

/// How the user answers a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasskeyAnswer {
    /// The option at this index of a choice.
    Choose(usize),
    /// The PIN the user typed.
    Pin(String),
    /// The user cancelled or closed the step.
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Option<PasskeyPrompt> {
        PasskeyPrompt::parse(7, json)
    }

    #[test]
    fn choice_lists_its_options() {
        let prompt = parse(
            r#"{"step":"choice","rp_id":"example.com","choice":"account_or_security_key","options":["ada","Use a security key"]}"#,
        )
        .expect("choice");
        assert_eq!(prompt.request_id, 7);
        assert_eq!(prompt.rp_id, "example.com");
        assert_eq!(
            prompt.step,
            PasskeyStep::Choice {
                choice: ChoiceKind::AccountOrSecurityKey,
                options: vec!["ada".into(), "Use a security key".into()],
            }
        );
    }

    #[test]
    fn security_key_step_reads_its_qr_code() {
        let modules = "10".repeat(21 * 21 / 2) + "1";
        let json = format!(
            r#"{{"step":"security_key","rp_id":"a.test","action":"create_passkey","phone":"shows_qr_code","qr_code":{{"size":21,"modules":"{modules}"}}}}"#
        );
        let Some(PasskeyPrompt {
            step:
                PasskeyStep::SecurityKey {
                    action,
                    qr_code: Some(code),
                    phone,
                },
            ..
        }) = parse(&json)
        else {
            panic!("security key step");
        };
        assert_eq!(action, SecurityKeyAction::CreatePasskey);
        assert_eq!(phone, Some(PhoneState::ShowsQrCode));
        assert!(code.is_dark(0, 0) && !code.is_dark(1, 0));
        assert!(!code.is_dark(21, 0), "outside the square is light");
    }

    #[test]
    fn security_key_step_without_a_phone_has_no_qr_code() {
        let prompt = parse(
            r#"{"step":"security_key","rp_id":"a.test","action":"sign_in","phone":null,"qr_code":null}"#,
        )
        .expect("security key");
        assert!(matches!(
            prompt.step,
            PasskeyStep::SecurityKey {
                qr_code: None,
                phone: None,
                ..
            }
        ));
    }

    #[test]
    fn a_qr_code_that_is_not_a_square_is_refused() {
        assert!(
            parse(
                r#"{"step":"security_key","rp_id":"a.test","action":"sign_in","phone":null,"qr_code":{"size":21,"modules":"101"}}"#
            )
            .is_none()
        );
    }

    #[test]
    fn pin_and_message_steps_parse() {
        let pin =
            parse(r#"{"step":"pin","rp_id":"a.test","reason":"new_browser_pin","shortest":6}"#)
                .expect("pin");
        assert_eq!(
            pin.step,
            PasskeyStep::Pin {
                reason: PinReason::NewBrowserPin,
                shortest: 6
            }
        );
        let message =
            parse(r#"{"step":"message","rp_id":"a.test","message":"security_key_pin_blocked"}"#)
                .expect("message");
        assert_eq!(
            message.step,
            PasskeyStep::Message {
                message: PasskeyMessage::SecurityKeyPinBlocked
            }
        );
    }

    #[test]
    fn unknown_steps_are_refused() {
        assert!(parse(r#"{"step":"hologram","rp_id":"a.test"}"#).is_none());
        assert!(parse("not json").is_none());
    }
}
