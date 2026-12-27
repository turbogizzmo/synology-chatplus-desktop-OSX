//! wry hands every WKNavigationAction to Tauri's `on_navigation` with only its
//! URL, including loads inside embedded frames. The service view's top-level
//! origin rule then treated each cross-origin iframe (Synology's notification
//! frame, video embeds) as a followed link: it was cancelled and opened in the
//! default browser. WebView2 never reports subframes there, so Windows was
//! unaffected.
//!
//! This proxy sits in front of wry's navigation delegate. Subframe loads proceed
//! as in any browser; main-frame navigations, new windows and downloads still go
//! to wry and through the app's trust checks unchanged. Every other delegate
//! method is forwarded to wry untouched.
//!
//! It also turns responses the server marks `Content-Disposition: attachment` into
//! downloads. wry only does so for types WebKit can't display, so a PDF or image
//! attachment replaced the chat page instead of being saved.
//!
//! It also reports the first load to `load_state`: WebKit tells wry nothing when
//! a page fails before committing (unreachable host, rejected certificate), so
//! without it the view would stay blank with no explanation.
use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject, Sel},
    sel, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_foundation::{ns_string, NSError, NSHTTPURLResponse, NSObject, NSObjectProtocol};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy, WKWebView,
};
use std::{cell::RefCell, collections::HashMap};

pub struct Ivars {
    inner: Retained<ProtocolObject<dyn WKNavigationDelegate>>,
    app: tauri::AppHandle,
    service_id: String,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ChatPlusFrameAwareNavigation"]
    #[ivars = Ivars]
    pub struct FrameAwareNavigation;

    unsafe impl NSObjectProtocol for FrameAwareNavigation {}

    unsafe impl WKNavigationDelegate for FrameAwareNavigation {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            webview: &WKWebView,
            action: &WKNavigationAction,
            handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            if subframe_load(action) {
                handler.call((WKNavigationActionPolicy::Allow,));
            } else {
                unsafe {
                    self.ivars()
                        .inner
                        .webView_decidePolicyForNavigationAction_decisionHandler(
                            webview, action, handler,
                        )
                }
            }
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            webview: &WKWebView,
            response: &WKNavigationResponse,
            handler: &block2::DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            if attachment_response(response) {
                handler.call((WKNavigationResponsePolicy::Download,));
            } else {
                unsafe {
                    self.ivars()
                        .inner
                        .webView_decidePolicyForNavigationResponse_decisionHandler(
                            webview, response, handler,
                        )
                }
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, webview: &WKWebView, navigation: Option<&WKNavigation>) {
            // A pending QuickConnect service parks on about:blank; that is not its page.
            let blank = unsafe { webview.URL() }
                .and_then(|url| url.scheme())
                .is_some_and(|scheme| scheme.to_string() == "about");
            if !blank {
                crate::load_state::ready(&self.ivars().app, &self.ivars().service_id);
            }
            let inner = &self.ivars().inner;
            if inner.respondsToSelector(sel!(webView:didCommitNavigation:)) {
                unsafe { inner.webView_didCommitNavigation(webview, navigation) }
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(
            &self,
            webview: &WKWebView,
            navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            let domain = error.domain().to_string();
            if let Some(reason) = crate::load_state::reason_for_url_error(&domain, error.code()) {
                crate::load_state::fail(&self.ivars().app, &self.ivars().service_id, reason);
            }
            let inner = &self.ivars().inner;
            if inner.respondsToSelector(sel!(webView:didFailProvisionalNavigation:withError:)) {
                unsafe {
                    inner.webView_didFailProvisionalNavigation_withError(webview, navigation, error)
                }
            }
        }
    }

    impl FrameAwareNavigation {
        // WebKit caches which delegate methods exist when the delegate is set;
        // report wry's so its commit/finish/download callbacks keep arriving.
        #[unsafe(method(respondsToSelector:))]
        fn responds_to_selector(&self, selector: Sel) -> bool {
            let own: bool = unsafe { msg_send![super(self), respondsToSelector: selector] };
            own || self.ivars().inner.respondsToSelector(selector)
        }

        #[unsafe(method(forwardingTargetForSelector:))]
        fn forwarding_target_for_selector(&self, _selector: Sel) -> *mut AnyObject {
            Retained::as_ptr(&self.ivars().inner) as *mut AnyObject
        }
    }
);

/// A load inside an existing child frame that is not a download.
fn subframe_load(action: &WKNavigationAction) -> bool {
    unsafe {
        // No target frame means a new window: wry and the UI delegate decide that.
        let Some(frame) = action.targetFrame() else {
            return false;
        };
        if frame.isMainFrame() {
            return false;
        }
        // shouldPerformDownload exists from macOS 11.3; downloads stay with wry.
        let download = action.respondsToSelector(sel!(shouldPerformDownload))
            && action.shouldPerformDownload();
        !download
    }
}

fn attachment_response(response: &WKNavigationResponse) -> bool {
    unsafe { response.response() }
        .downcast_ref::<NSHTTPURLResponse>()
        .and_then(|http| http.valueForHTTPHeaderField(ns_string!("Content-Disposition")))
        .is_some_and(|value| attachment_disposition(&value.to_string()))
}

fn attachment_disposition(value: &str) -> bool {
    value
        .split(';')
        .next()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("attachment"))
}

thread_local! {
    // WebKit holds its navigation delegate weakly; keep one proxy per service view.
    static INSTALLED: RefCell<HashMap<String, Retained<FrameAwareNavigation>>> =
        RefCell::new(HashMap::new());
}

pub fn install(
    app: &tauri::AppHandle,
    label: &str,
    service_id: &str,
    view: &WKWebView,
    mtm: MainThreadMarker,
) {
    let Some(current) = (unsafe { view.navigationDelegate() }) else {
        return;
    };
    // Re-attaching the same view must not stack proxies.
    if current.isKindOfClass(FrameAwareNavigation::class()) {
        return;
    }
    let proxy = mtm.alloc::<FrameAwareNavigation>().set_ivars(Ivars {
        inner: current,
        app: app.clone(),
        service_id: service_id.to_string(),
    });
    let proxy: Retained<FrameAwareNavigation> = unsafe { msg_send![super(proxy), init] };
    unsafe { view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*proxy))) };
    INSTALLED.with(|installed| {
        installed.borrow_mut().insert(label.to_string(), proxy);
    });
}

#[cfg(test)]
mod tests {
    use super::attachment_disposition;
    #[test]
    fn only_an_attachment_disposition_forces_a_download() {
        for value in [
            "attachment",
            "Attachment; filename=\"a.pdf\"",
            " attachment ;x=1",
        ] {
            assert!(attachment_disposition(value), "{value}");
        }
        for value in [
            "",
            "inline",
            "inline; filename=\"attachment.pdf\"",
            "attachments",
        ] {
            assert!(!attachment_disposition(value), "{value}");
        }
    }
}
