//! The WebKit side of [`super::Job`]: an offscreen web view, never shown and never in a window.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSImageCompressionFactor, NSRectFill};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSData, NSDate, NSDefaultRunLoopMode, NSDictionary, NSError, NSNumber, NSObjectNSKeyValueCoding, NSRunLoop, NSString, ns_string};
use objc2_web_kit::{WKPDFConfiguration, WKSnapshotConfiguration, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};

use super::{FONTS_LOADING, Format, MEASURE_JS, PAPER, START_HEIGHT, START_WIDTH, Scale, TIMEOUT, XHTML_JS, parse_size, svg, too_big};

/// Runs the main run loop for up to `seconds`, so WebKit's callbacks arrive.
pub(super) fn spin(seconds: f64) {
    let run = NSRunLoop::currentRunLoop();
    // SAFETY: the default mode and a fresh date are valid for as long as the call runs.
    unsafe { run.runMode_beforeDate(NSDefaultRunLoopMode, &NSDate::dateWithTimeIntervalSinceNow(seconds)) };
}

type Slot<T> = Rc<RefCell<Option<T>>>;

/// How many times a version is laid out again at its own size before it is drawn: text that
/// wrapped at the first width settles in one, and a page sized by its view (`100vh`) stops here.
const LAYOUTS_MAX: u8 = 3;

enum Step {
    Loading,
    /// Waiting for a measure: the size laid out at before it (none at first), and how many
    /// layouts so far.
    Measuring { slot: Slot<Result<String, String>>, laid: Option<(f64, f64)>, layouts: u8 },
    Drawing { out: Slot<Result<Vec<u8>, String>> },
}

pub(super) struct Job {
    web: Retained<WKWebView>,
    format: Format,
    scale: Scale,
    step: Step,
    started: Instant,
}

fn rect(width: f64, height: f64) -> CGRect {
    CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height))
}

fn error_text(error: *mut NSError) -> String {
    // SAFETY: WebKit hands either null or a valid NSError to its completion handlers.
    match unsafe { error.as_ref() } {
        Some(error) => error.localizedDescription().to_string(),
        None => "WebKit gave nothing back.".into(),
    }
}

/// A completion handler for `evaluateJavaScript` that keeps the string it gives in `slot`.
fn string_handler(slot: &Slot<Result<String, String>>) -> RcBlock<dyn Fn(*mut AnyObject, *mut NSError)> {
    let slot = slot.clone();
    RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        // SAFETY: the value is null or a valid object for the call; only an NSString is read.
        let text = unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>()).map(|text| text.to_string());
        *slot.borrow_mut() = Some(text.ok_or_else(|| error_text(error)));
    })
}

impl Job {
    pub(super) fn start(html: &str, format: Format, scale: Scale) -> Result<Job, String> {
        let mtm = MainThreadMarker::new().ok_or("Pictures are drawn on the main thread.")?;
        // SAFETY: every call below is on the main thread (mtm) with valid, retained objects.
        let web = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            // The page's own scripts never run; the two this file asks for still do.
            config.defaultWebpagePreferences().setAllowsContentJavaScript(false);
            let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), rect(START_WIDTH, START_HEIGHT), &config);
            // No white of its own: the paper is laid behind it, as on the canvas.
            web.setValue_forKey(Some(&NSNumber::new_bool(false)), ns_string!("drawsBackground"));
            web.loadHTMLString_baseURL(&NSString::from_str(html), None);
            web
        };
        Ok(Job { web, format, scale, step: Step::Loading, started: Instant::now() })
    }

    pub(super) fn poll(&mut self) -> Option<Result<Vec<u8>, String>> {
        if self.started.elapsed() > TIMEOUT {
            return Some(Err("Drawing the picture took too long.".into()));
        }
        match &self.step {
            Step::Loading => {
                // SAFETY: main thread; the view is retained.
                if unsafe { self.web.isLoading() } {
                    return None;
                }
                self.step = Step::Measuring { slot: self.measure(), laid: None, layouts: 0 };
                None
            },
            Step::Measuring { slot, laid, layouts } => {
                let measured = slot.borrow_mut().take()?;
                let (laid, layouts) = (*laid, *layouts);
                let text = match measured {
                    Ok(text) => text,
                    Err(error) => return Some(Err(error)),
                };
                // Its own fonts (inline `@font-face`) are still loading: measure again once they are.
                if text == FONTS_LOADING {
                    self.step = Step::Measuring { slot: self.measure(), laid, layouts };
                    return None;
                }
                let Some((width, height)) = parse_size(&text) else { return Some(Err("The version couldn't be measured.".into())) };
                if let Some(why) = too_big(width, height, self.format, self.scale) {
                    return Some(Err(why));
                }
                if laid != Some((width, height)) && layouts < LAYOUTS_MAX {
                    // Laid out again at its own size, then measured again.
                    self.web.setFrame(rect(width, height));
                    self.step = Step::Measuring { slot: self.measure(), laid: Some((width, height)), layouts: layouts + 1 };
                    return None;
                }
                let (width, height) = laid.unwrap_or((width, height));
                let out: Slot<Result<Vec<u8>, String>> = Rc::default();
                self.draw(width, height, &out);
                self.step = Step::Drawing { out };
                None
            },
            Step::Drawing { out } => out.borrow_mut().take(),
        }
    }

    /// Asks the page for its size ([`MEASURE_JS`]).
    fn measure(&self) -> Slot<Result<String, String>> {
        let slot: Slot<Result<String, String>> = Rc::default();
        let handler = string_handler(&slot);
        // SAFETY: main thread; the view is retained and WebKit copies the handler.
        unsafe { self.web.evaluateJavaScript_completionHandler(&NSString::from_str(MEASURE_JS), Some(&handler)) };
        slot
    }

    fn draw(&self, width: f64, height: f64, out: &Slot<Result<Vec<u8>, String>>) {
        let mtm = MainThreadMarker::new().expect("polled on the main thread");
        let out = out.clone();
        match self.format {
            Format::Png | Format::Jpg => {
                let (format, scale) = (self.format, f64::from(self.scale.get()));
                let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                    // SAFETY: WebKit hands null or a valid image; it is retained before use.
                    let done = match unsafe { Retained::retain(image) } {
                        Some(image) => encode(&image, width, height, scale, format),
                        None => Err(error_text(error)),
                    };
                    *out.borrow_mut() = Some(done);
                });
                // SAFETY: main thread; the configuration and handler are valid for the call.
                unsafe {
                    let config = WKSnapshotConfiguration::new(mtm);
                    config.setRect(rect(width, height));
                    // Drawn again at the size wanted, not scaled up from 1x.
                    config.setSnapshotWidth(Some(&NSNumber::new_f64(width * scale)));
                    config.setAfterScreenUpdates(true);
                    self.web.takeSnapshotWithConfiguration_completionHandler(Some(&config), &handler);
                }
            },
            Format::Pdf => {
                let handler = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
                    // SAFETY: WebKit hands null or valid data for the call.
                    let done = match unsafe { data.as_ref() } {
                        Some(data) if data.length() > 0 => Ok(data.to_vec()),
                        _ => Err(error_text(error)),
                    };
                    *out.borrow_mut() = Some(done);
                });
                // SAFETY: as above.
                unsafe {
                    let config = WKPDFConfiguration::new(mtm);
                    config.setRect(rect(width, height));
                    self.web.createPDFWithConfiguration_completionHandler(Some(&config), &handler);
                }
            },
            Format::Svg => {
                let handler = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
                    // SAFETY: as in `string_handler`.
                    let text = unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>()).map(|text| text.to_string());
                    *out.borrow_mut() = Some(text.map(|xhtml| svg(&xhtml, width, height).into_bytes()).ok_or_else(|| error_text(error)));
                });
                // SAFETY: as above.
                unsafe { self.web.evaluateJavaScript_completionHandler(&NSString::from_str(XHTML_JS), Some(&handler)) };
            },
            Format::Html => *out.borrow_mut() = Some(Err("HTML is written as it is, not drawn.".into())),
        }
    }
}

/// `image` (a snapshot `width` × `height` CSS pixels) as a PNG or JPG of exactly
/// `width·scale` × `height·scale` pixels, on the canvas's paper.
fn encode(image: &NSImage, width: f64, height: f64, scale: f64, format: Format) -> Result<Vec<u8>, String> {
    let (pw, ph) = ((width * scale).round() as isize, (height * scale).round() as isize);
    // SAFETY: a fresh bitmap the size asked for, drawn into on this (main) thread only.
    unsafe {
        let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            pw,
            ph,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
        .ok_or("Couldn't make the picture.")?;
        rep.setSize(CGSize::new(width, height));
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep).ok_or("Couldn't draw the picture.")?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        let (r, g, b) = PAPER;
        NSColor::colorWithSRGBRed_green_blue_alpha(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, 1.0).setFill();
        NSRectFill(rect(width, height));
        image.drawInRect(rect(width, height));
        context.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();
        let data = match format {
            Format::Jpg => {
                let quality = NSNumber::new_f64(0.92);
                let properties = NSDictionary::from_slices(&[NSImageCompressionFactor], &[&*quality as &AnyObject]);
                rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &properties)
            },
            _ => rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()),
        };
        data.map(|data| data.to_vec()).ok_or_else(|| "Couldn't write the picture.".into())
    }
}
