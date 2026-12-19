// SPDX-License-Identifier: GPL-3.0-only

//! Checking the signed-in account's password with PAM, as a screen locker does. `libpam` is
//! loaded when first needed rather than linked, so Elaris starts where it is missing and only
//! this check is unavailable there.
//!
//! The service is `elaris` when the system has a PAM file for it, which packages may ship; else
//! `password-auth` where the system has it (Fedora and RHEL), the stack that checks the password
//! alone; else `login`, which screen lockers also use. A `login` stack that tries a fingerprint
//! reader first would hold the typed password until the reader gives up. As those run, a wrong
//! password makes the check wait before it answers, and only the account Elaris runs as can be
//! checked.
// Tests answer for the device owner themselves; only the conversation is tested here.
#![cfg_attr(test, allow(dead_code))]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

use elaris::passwords::Secret;
use zeroize::{Zeroize, Zeroizing};

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_SILENT: c_int = 0x8000;

#[repr(C)]
struct PamMessage {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct PamResponse {
    text: *mut c_char,
    code: c_int,
}

type Converse = unsafe extern "C" fn(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConversation {
    converse: Converse,
    data: *mut c_void,
}

type Start = unsafe extern "C" fn(
    service: *const c_char,
    user: *const c_char,
    conversation: *const PamConversation,
    handle: *mut *mut c_void,
) -> c_int;
type Authenticate = unsafe extern "C" fn(handle: *mut c_void, flags: c_int) -> c_int;
type End = unsafe extern "C" fn(handle: *mut c_void, status: c_int) -> c_int;

struct Library {
    start: Start,
    authenticate: Authenticate,
    end: End,
}

// SAFETY: the table holds plain function pointers into a library that is never unloaded.
unsafe impl Send for Library {}
// SAFETY: as above.
unsafe impl Sync for Library {}

fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            // SAFETY: loading libpam runs only its constructors; the handle is kept for the life
            // of the process, so the symbols stay valid.
            unsafe {
                let handle =
                    libc::dlopen(c"libpam.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if handle.is_null() {
                    return None;
                }
                let symbol = |name: &CStr| {
                    let symbol = libc::dlsym(handle, name.as_ptr());
                    (!symbol.is_null()).then_some(symbol)
                };
                Some(Library {
                    start: std::mem::transmute::<*mut c_void, Start>(symbol(c"pam_start")?),
                    authenticate: std::mem::transmute::<*mut c_void, Authenticate>(symbol(
                        c"pam_authenticate",
                    )?),
                    end: std::mem::transmute::<*mut c_void, End>(symbol(c"pam_end")?),
                })
            }
        })
        .as_ref()
}

/// Whether PAM can be asked here, and the account it would check.
pub(crate) fn available() -> bool {
    library().is_some() && account().is_some()
}

/// The name of the account Elaris runs as.
pub(crate) fn account() -> Option<String> {
    static ACCOUNT: OnceLock<Option<String>> = OnceLock::new();
    ACCOUNT
        .get_or_init(|| {
            let mut buffer = vec![0 as c_char; 16 * 1024];
            // SAFETY: a zeroed passwd is a valid out parameter.
            let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
            let mut found = std::ptr::null_mut();
            // SAFETY: every pointer is valid for the call, and the buffer outlives `entry`'s use.
            let status = unsafe {
                libc::getpwuid_r(
                    libc::getuid(),
                    &mut entry,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut found,
                )
            };
            if status != 0 || found.is_null() || entry.pw_name.is_null() {
                return None;
            }
            // SAFETY: getpwuid_r filled `pw_name` with a NUL-terminated string in `buffer`.
            let name = unsafe { CStr::from_ptr(entry.pw_name) };
            name.to_str().ok().map(str::to_owned)
        })
        .clone()
}

/// The PAM service to check with: Elaris's own when installed, else the system's stack for a
/// password alone, else the one for logging in.
fn service() -> &'static CStr {
    let installed = |name: &str| {
        ["/etc/pam.d", "/usr/lib/pam.d", "/usr/share/pam.d"]
            .iter()
            .any(|dir| Path::new(dir).join(name).is_file())
    };
    if installed("elaris") {
        c"elaris"
    } else if installed("password-auth") {
        c"password-auth"
    } else {
        c"login"
    }
}

/// Whether `password` is the account's password. Blocks, for seconds after a wrong one, so call
/// it off the UI thread. Anything but a clear yes, including a missing `libpam`, is no.
pub(crate) fn check(password: &Secret) -> bool {
    let (Some(library), Some(account)) = (library(), account()) else {
        return false;
    };
    let Ok(account) = CString::new(account) else {
        return false;
    };
    // Built at its final size, so no copy is left behind by growing it.
    let mut bytes = Zeroizing::new(Vec::with_capacity(password.expose().len() + 1));
    bytes.extend_from_slice(password.expose().as_bytes());
    bytes.push(0);
    let Ok(password) = CStr::from_bytes_with_nul(&bytes) else {
        return false;
    };
    let conversation = PamConversation {
        converse,
        data: password.as_ptr().cast_mut().cast(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: the strings and the conversation outlive the PAM transaction, which ends here.
    unsafe {
        let status = (library.start)(
            service().as_ptr(),
            account.as_ptr(),
            &conversation,
            &mut handle,
        );
        if status != PAM_SUCCESS || handle.is_null() {
            return false;
        }
        let status = (library.authenticate)(handle, PAM_SILENT);
        (library.end)(handle, status);
        status == PAM_SUCCESS
    }
}

/// Answers each hidden prompt with the password, and nothing else; PAM frees the answers.
unsafe extern "C" fn converse(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    let Ok(count) = usize::try_from(count) else {
        return PAM_CONV_ERR;
    };
    if count == 0 || messages.is_null() || responses.is_null() || data.is_null() {
        return PAM_CONV_ERR;
    }
    // SAFETY: PAM frees the array and each answer with free(), so both come from calloc.
    let answers =
        unsafe { libc::calloc(count, std::mem::size_of::<PamResponse>()) }.cast::<PamResponse>();
    if answers.is_null() {
        return PAM_BUF_ERR;
    }
    // SAFETY: `data` is the NUL-terminated password `check` passed, alive for the transaction.
    let password = unsafe { CStr::from_ptr(data.cast::<c_char>()) };
    for index in 0..count {
        // Linux-PAM passes an array of pointers to messages.
        // SAFETY: PAM passes `count` valid message pointers.
        let message = unsafe { &**messages.add(index) };
        if message.style == PAM_PROMPT_ECHO_OFF {
            // SAFETY: strdup copies a NUL-terminated string PAM will free.
            let copy = unsafe { libc::strdup(password.as_ptr()) };
            if copy.is_null() {
                // SAFETY: frees what was allocated above; PAM never sees the array.
                unsafe { free_answers(answers, index) };
                return PAM_BUF_ERR;
            }
            // SAFETY: `index` is within the `count` answers allocated above.
            unsafe { (*answers.add(index)).text = copy };
        }
    }
    // SAFETY: `responses` is PAM's out parameter.
    unsafe { *responses = answers };
    PAM_SUCCESS
}

/// Wipes and frees the first `filled` answers and the array.
unsafe fn free_answers(answers: *mut PamResponse, filled: usize) {
    for index in 0..filled {
        // SAFETY: the caller allocated `filled` answers, each text from strdup or null.
        let text = unsafe { (*answers.add(index)).text };
        if !text.is_null() {
            // SAFETY: a NUL-terminated string strdup made.
            unsafe {
                let length = libc::strlen(text);
                std::slice::from_raw_parts_mut(text.cast::<u8>(), length).zeroize();
                libc::free(text.cast());
            }
        }
    }
    // SAFETY: the array came from calloc.
    unsafe { libc::free(answers.cast()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_conversation_answers_hidden_prompts_with_the_password_only() {
        let password = c"hunter2";
        let prompt = PamMessage {
            style: PAM_PROMPT_ECHO_OFF,
            text: c"Password: ".as_ptr(),
        };
        let info = PamMessage {
            style: 4,
            text: c"Last login".as_ptr(),
        };
        let mut messages = [&raw const prompt, &raw const info];
        let mut answers = std::ptr::null_mut();
        // SAFETY: the messages and the password outlive the call, as PAM's do.
        let status = unsafe {
            converse(
                2,
                messages.as_mut_ptr(),
                &mut answers,
                password.as_ptr().cast_mut().cast(),
            )
        };
        assert_eq!(status, PAM_SUCCESS);
        // SAFETY: the conversation filled two answers.
        unsafe {
            let first = &*answers;
            assert_eq!(CStr::from_ptr(first.text), password);
            assert!((*answers.add(1)).text.is_null());
            free_answers(answers, 2);
        }
    }

    #[test]
    fn the_conversation_refuses_nonsense() {
        let mut answers = std::ptr::null_mut();
        // SAFETY: null messages are refused before they are read.
        let status = unsafe {
            converse(
                1,
                std::ptr::null_mut(),
                &mut answers,
                c"x".as_ptr().cast_mut().cast(),
            )
        };
        assert_eq!(status, PAM_CONV_ERR);
        assert!(answers.is_null());
    }
}
