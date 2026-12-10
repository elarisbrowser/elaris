# Passkeys

Status of WebAuthn support, what Apple requires for iCloud Keychain passkeys, and the open work. Written from
reading the code on 2026-12-07; none of the follow-up work below has been built or tested.

## How passkeys work today

| Layer | Where | Role |
| --- | --- | --- |
| UI bridge | `bridge/src/passkey/passkey_prompter.*` | Turns Ladybird's passkey steps (choice, security key and QR code, PIN, message) into JSON for the Elaris UI. Touches no OS passkey API. |
| macOS backend | `vendor/ladybird/Libraries/LibWebView/PlatformAuthenticatorBackendMacOS.mm` | Stores **Ladybird's own** passkeys as generic-password keychain items (service "Ladybird Passkeys"). Touch ID or password through `LAContext`. |
| Linux backend | `vendor/ladybird/Libraries/LibWebView/PlatformAuthenticatorBackendLinux.cpp` | Not reviewed yet. |
| Phone / QR code | Hub helper | Has the Bluetooth entitlement (`signing.py` `DEVICE_GRANTS`). |

These passkeys are browser-local: they do not sync, and iCloud Keychain, Safari and other browsers cannot see them.
They need **no permission from Apple**.

## Apple: what needs approval

| Goal | Apple approval? |
| --- | --- |
| Browser-local passkeys (today) | No |
| Passkeys in the user's iCloud Keychain, and the system Touch ID passkey sheet | **Yes** |
| Saved passwords / Apple Passwords autofill | Separate: credential-provider extensions. Third-party browsers cannot read iCloud Keychain passwords directly. |

For iCloud Keychain passkeys a third-party browser uses AuthenticationServices
(`ASAuthorizationWebBrowserPublicKeyCredentialManager`, macOS 13.3+), which requires:

- The restricted entitlement `com.apple.developer.web-browser.public-key-credential`, requested from Apple and granted
  per team and app ID. Approval is not instant.
- A Developer ID or App Store signed build with a provisioning profile. Ad-hoc signed `cargo run` builds will not work.
- The user's one-time "allow this browser to use passkeys" prompt.

This is from memory of Apple's rules, not checked against their documentation. Verify before relying on it.

## Testing

`benchmarks/passkeys.html` times `create()` and `get()` and shows feature support. Serve it over localhost (see
`benchmarks/README.md`); `file://` pages get an opaque origin and fail with
`NotAllowedError: An opaque origin cannot use public key credentials`.

## TODO

- [ ] Fix or explain the opaque-origin error seen when running the benchmark. Confirm it was `file://`, and that
      `http://localhost:8123/passkeys.html` shows `Origin: http://localhost:8123` in Elaris.
- [ ] Run the benchmark end to end on macOS and Linux against the existing backends. Not done yet.
- [ ] Request the `com.apple.developer.web-browser.public-key-credential` entitlement from Apple.
- [ ] Check whether Ladybird's `PlatformAuthenticatorBackend` interface can take a backend from `bridge/` without
      patching `vendor/ladybird`. This decides how large the next item is.
- [ ] Write an AuthenticationServices backend in `bridge/` (macOS only, behind the shared interface).
- [ ] Allow the new entitlement in `packaging/macos/signing.py` for the main app binary only, with a check that no
      other binary carries it.
- [ ] Review the Linux backend (keyring, locked-keyring handling) and note its limits here.

## FIXME

- Upstream FIXME in `PlatformAuthenticatorBackendMacOS.mm`: private keys are kept as exportable keychain data, not
  non-exportable or Secure Enclave keys tied to user verification. Needs the data protection keychain, so a build signed
  with the entitlements for it. Vendored: track it, do not edit it.
- `signing.py` rejects every entitlement outside `ENTITLEMENTS_ALLOWED` and the per-helper device grants. It must change
  deliberately before the passkey entitlement can ship.
