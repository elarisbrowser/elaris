// SPDX-License-Identifier: GPL-3.0-only

//! Native navigation, policy and chrome state for the debug-only preview.

use block2::Block;
use objc2_05::rc::Retained;
use objc2_05::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, Sel};
use objc2_05::{ClassType, class, msg_send, msg_send_id, sel};
use objc2_app_kit_02::NSView;
use objc2_foundation_02::{NSString, NSURL};

use crate::app::PageNavigation;
use crate::tab::Tab;

pub(super) fn is_web_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !rest.split(['/', '?', '#']).next().unwrap_or("").is_empty()
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(super) fn install_policy(view: &NSView) -> Option<Retained<AnyObject>> {
    const NAME: &str = "ElarisWebKitPreviewNavigation";
    let class = if let Some(class) = AnyClass::get(NAME) {
        class
    } else {
        let mut class = ClassBuilder::new(NAME, objc2_05::runtime::NSObject::class())?;
        if let Some(protocol) = AnyProtocol::get("WKNavigationDelegate") {
            class.add_protocol(protocol);
        }
        // SAFETY: This selector is the WKNavigationDelegate method with its
        // NSInteger policy completion block. All callbacks are on AppKit's main thread.
        unsafe {
            class.add_method(
                sel!(webView:decidePolicyForNavigationAction:decisionHandler:),
                decide as unsafe extern "C" fn(
                    *const AnyObject,
                    Sel,
                    *const AnyObject,
                    *const AnyObject,
                    *const Block<dyn Fn(isize)>,
                ),
            );
        }
        class.register()
    };
    // SAFETY: The delegate remains retained by Host for the lifetime of this WKWebView.
    unsafe {
        let policy: Retained<AnyObject> = msg_send_id![class, new];
        let _: () = msg_send![view, setNavigationDelegate: &*policy];
        Some(policy)
    }
}

unsafe extern "C" fn decide(
    _: *const AnyObject,
    _: Sel,
    _: *const AnyObject,
    action: *const AnyObject,
    handler: *const Block<dyn Fn(isize)>,
) {
    // SAFETY: WebKit owns the callback arguments for the duration of this call.
    let Some(handler) = (unsafe { handler.as_ref() }) else {
        return;
    };
    let allowed = (unsafe { action.as_ref() }).is_some_and(|action| unsafe {
        let request: Option<Retained<AnyObject>> = msg_send_id![action, request];
        let frame: Option<Retained<AnyObject>> = msg_send_id![action, targetFrame];
        request.zip(frame).is_some_and(|(request, frame)| {
            let url: Option<Retained<NSURL>> = msg_send_id![&*request, URL];
            let main: bool = msg_send![&*frame, isMainFrame];
            let address = url.as_deref().and_then(url_string);
            address.as_deref().is_some_and(|address| {
                is_web_url(address)
                    || address == "about:blank"
                    || (!main && address.starts_with("data:"))
            })
        })
    });
    handler.call((if allowed { 1 } else { 0 },));
}

fn url_string(url: &NSURL) -> Option<String> {
    // SAFETY: This NSURL is retained while converting its absolute address.
    let absolute: Option<Retained<NSString>> = unsafe { msg_send_id![url, absoluteString] };
    absolute.map(|s| s.to_string())
}

pub(super) fn load(view: &NSView, address: &str) {
    if !is_web_url(address) {
        return;
    }
    let address = NSString::from_str(address);
    // SAFETY: The caller owns the WKWebView on AppKit's main thread.
    unsafe {
        let url: Option<Retained<NSURL>> = msg_send_id![class!(NSURL), URLWithString: &*address];
        if let Some(url) = url {
            let request: Retained<AnyObject> =
                msg_send_id![class!(NSURLRequest), requestWithURL: &*url];
            let _: *mut AnyObject = msg_send![view, loadRequest: &*request];
        }
    }
}

pub(super) fn apply(view: &NSView, action: PageNavigation) {
    // SAFETY: The caller owns a WKWebView on AppKit's main thread.
    unsafe {
        let _: *mut AnyObject = match action {
            PageNavigation::Back => msg_send![view, goBack],
            PageNavigation::Forward => msg_send![view, goForward],
            PageNavigation::Reload => msg_send![view, reload],
            PageNavigation::ReloadWithoutCache => msg_send![view, reloadFromOrigin],
            PageNavigation::Stop => {
                let _: () = msg_send![view, stopLoading];
                return;
            }
        };
    }
}

pub(super) fn sync(view: &NSView, tab: &mut Tab) -> bool {
    // SAFETY: The retained view is a WKWebView, used only on the main thread.
    let (address, title, back, forward, loading) = unsafe {
        let url: Option<Retained<NSURL>> = msg_send_id![view, URL];
        let title: Option<Retained<NSString>> = msg_send_id![view, title];
        (
            url.as_deref().and_then(url_string).filter(|value| is_web_url(value)),
            title.map(|value| value.to_string()).filter(|value| !value.is_empty()),
            msg_send![view, canGoBack],
            msg_send![view, canGoForward],
            msg_send![view, isLoading],
        )
    };
    let mut changed = false;
    if address != tab.webkit_address {
        tab.webkit_address = address;
        changed = true;
    }
    if let Some(title) = title
        && title != tab.title
    {
        tab.title = title;
        changed = true;
    }
    changed |= tab.can_go_back != back || tab.can_go_forward != forward || tab.loading != loading;
    (tab.can_go_back, tab.can_go_forward, tab.loading) = (back, forward, loading);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_preview_only_accepts_absolute_web_addresses() {
        for url in ["https://example.com/", "http://127.0.0.1:8000/path"] {
            assert!(is_web_url(url));
        }
        for url in [
            "file:///etc/hosts",
            "javascript:alert(1)",
            "elaris://settings",
            "https:///no-host",
            "https://bad host/",
        ] {
            assert!(!is_web_url(url));
        }
    }
}
