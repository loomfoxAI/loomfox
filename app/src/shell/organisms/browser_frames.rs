//! The frames inside a page load without the bot's browser rules. On macOS wry asks its
//! navigation handler about every navigation, the page's own frames included: a sign-in page's
//! browser check (Cloudflare) or its Google button. The rules are about the pages a bot opens, so
//! checking those frames against them broke sign-in on sites like claude.ai ("Couldn't verify
//! your browser"). A delegate placed in front of wry's answers frame loads itself and passes every
//! other call on to wry's, which still runs the rules for the page itself, new windows and
//! downloads.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_web_kit::{WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKWebView};

pub struct Ivars {
    /// wry's navigation delegate, which everything but a frame's load goes to.
    inner: Retained<ProtocolObject<dyn WKNavigationDelegate>>,
    /// Whether a frame may load this address (a web page, not a site the rules block).
    frame_allows: Box<dyn Fn(&str) -> bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LoomfoxFrameDelegate"]
    #[ivars = Ivars]
    pub struct FrameDelegate;

    unsafe impl NSObjectProtocol for FrameDelegate {}

    unsafe impl WKNavigationDelegate for FrameDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            webview: &WKWebView,
            action: &WKNavigationAction,
            handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let frame_url = unsafe { frame_load(action) };
            match frame_url {
                Some(url) => {
                    let allow = url.as_deref().is_some_and(|url| (self.ivars().frame_allows)(url));
                    handler.call((if allow { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel },));
                },
                None => unsafe {
                    self.ivars().inner.webView_decidePolicyForNavigationAction_decisionHandler(webview, action, handler);
                },
            }
        }
    }

    impl FrameDelegate {
        #[unsafe(method(respondsToSelector:))]
        fn responds(&self, selector: Sel) -> bool {
            let own: bool = unsafe { msg_send![super(self), respondsToSelector: selector] };
            own || self.ivars().inner.respondsToSelector(selector)
        }

        #[unsafe(method_id(forwardingTargetForSelector:))]
        fn forward(&self, _selector: Sel) -> Option<Retained<AnyObject>> {
            let inner: &AnyObject = self.ivars().inner.as_ref();
            Some(inner.retain())
        }
    }
);

/// For a load inside one of the page's frames (not the page, not a new window, not a download):
/// its address, if it has one. `None` for every other navigation.
///
/// # Safety
/// `action` comes from WebKit's navigation delegate call.
#[allow(clippy::option_option)]
unsafe fn frame_load(action: &WKNavigationAction) -> Option<Option<String>> {
    let frame = unsafe { action.targetFrame() }?;
    if unsafe { frame.isMainFrame() } {
        return None;
    }
    let download = action.respondsToSelector(sel!(shouldPerformDownload)) && unsafe { action.shouldPerformDownload() };
    if download {
        return None;
    }
    let url = unsafe { action.request() }.URL().and_then(|url| url.absoluteString()).map(|url| url.to_string());
    Some(url)
}

/// The key the delegate is kept under on its web view.
static KEY: u8 = 0;

/// Puts the frame delegate in front of `webview`'s own (wry's).
pub fn install(webview: &wry::WebView, frame_allows: Box<dyn Fn(&str) -> bool>) {
    use wry::WebViewExtMacOS;
    let Some(mtm) = MainThreadMarker::new() else { return };
    let view = webview.webview();
    let Some(inner) = (unsafe { view.navigationDelegate() }) else { return };
    let this = FrameDelegate::alloc(mtm).set_ivars(Ivars { inner, frame_allows });
    let this: Retained<FrameDelegate> = unsafe { msg_send![super(this), init] };
    unsafe {
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*this)));
        // A web view holds its delegate weakly: the delegate lives as long as the web view.
        let object: *const AnyObject = (&**view as &AnyObject) as *const AnyObject;
        objc2::ffi::objc_setAssociatedObject(
            object.cast_mut(),
            (&raw const KEY).cast::<c_void>(),
            Retained::as_ptr(&this).cast::<AnyObject>().cast_mut(),
            objc2::ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
}
