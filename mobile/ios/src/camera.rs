//! The back camera, for scanning the pairing code: its frames, drawn by GPUI as a surface, and
//! the QR codes iOS reads in them (AVCaptureMetadataOutput, the system's own reader).
//!
//! Frames and codes arrive on a capture queue and wait in [`Feed`] for the screen to take them.

use std::sync::{Arc, Mutex};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureMetadataOutput,
    AVCaptureMetadataOutputObjectsDelegate, AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset1280x720,
    AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
    AVMediaTypeVideo, AVMetadataMachineReadableCodeObject, AVMetadataObject, AVMetadataObjectTypeQRCode,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{CVPixelBuffer, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

/// A camera frame, as GPUI's surface element takes it.
pub struct Frame(pub CFRetained<CVPixelBuffer>);

// SAFETY: a CVPixelBuffer is reference counted and immutable once captured; the capture queue
// hands it over and doesn't write to it again.
unsafe impl Send for Frame {}

/// What the camera has seen since the screen last looked.
#[derive(Default)]
pub struct Feed {
    pub frame: Option<Frame>,
    pub code: Option<String>,
}

pub type Shared = Arc<Mutex<Feed>>;

/// Whether the camera may be used, asking the first time. `done` gets the answer on some
/// thread of the system's.
pub fn ask_access(done: impl Fn(bool) + Send + Sync + 'static) {
    // SAFETY: AVMediaTypeVideo is a constant the framework defines.
    let Some(video) = (unsafe { AVMediaTypeVideo }) else { return done(false) };
    // SAFETY: plain class methods, called with the framework's own media type.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) } {
        AVAuthorizationStatus::Authorized => done(true),
        AVAuthorizationStatus::NotDetermined => {
            let block = RcBlock::new(move |granted: Bool| done(granted.as_bool()));
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &block) };
        },
        _ => done(false),
    }
}

/// A running capture session. Stops when dropped.
pub struct Camera {
    session: Retained<AVCaptureSession>,
    _frames: Retained<FrameTaker>,
    _codes: Retained<CodeReader>,
}

impl Camera {
    /// Starts the back camera, sending its frames and the QR codes it reads to `feed`. Fails on
    /// a phone with no camera (the Simulator) or when access was refused.
    pub fn start(feed: Shared) -> Result<Self, String> {
        // SAFETY: every call below is AVFoundation's documented setup of a capture session,
        // made with objects created here and kept alive in the returned Camera.
        unsafe {
            let video = AVMediaTypeVideo.ok_or("no video media type")?;
            let device = AVCaptureDevice::defaultDeviceWithMediaType(video).ok_or("This phone has no camera.")?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(|error| error.localizedDescription().to_string())?;
            let session = AVCaptureSession::new();
            session.beginConfiguration();
            session.setSessionPreset(AVCaptureSessionPreset1280x720);
            if !session.canAddInput(&input) {
                return Err("The camera is in use.".into());
            }
            session.addInput(&input);

            let queue = DispatchQueue::new("si.loomfox.camera", DispatchQueueAttr::SERIAL);

            let frames = AVCaptureVideoDataOutput::new();
            frames.setAlwaysDiscardsLateVideoFrames(true);
            let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
            let key: &CFString = kCVPixelBufferPixelFormatTypeKey;
            let key: &NSString = &*(key as *const CFString).cast::<NSString>();
            let settings = NSDictionary::from_slices(&[key], &[&*format as &objc2::runtime::AnyObject]);
            frames.setVideoSettings(Some(&settings));
            let taker = FrameTaker::new(feed.clone());
            frames.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*taker)), Some(&queue));
            if session.canAddOutput(&frames) {
                session.addOutput(&frames);
            }
            // Frames come in the sensor's landscape; the screen is portrait.
            if let Some(connection) = frames.connectionWithMediaType(video) {
                portrait(&connection);
            }

            let codes = AVCaptureMetadataOutput::new();
            if !session.canAddOutput(&codes) {
                return Err("The camera can't read codes.".into());
            }
            session.addOutput(&codes);
            let reader = CodeReader::new(feed);
            codes.setMetadataObjectsDelegate_queue(Some(ProtocolObject::from_ref(&*reader)), Some(&queue));
            // Set after adding the output: only then does it know QR codes are available.
            codes.setMetadataObjectTypes(Some(&NSArray::from_slice(&[AVMetadataObjectTypeQRCode])));
            session.commitConfiguration();

            // startRunning blocks while the camera spins up, so not on the main thread.
            let running = session.clone();
            let starting = SendSession(running);
            queue.exec_async(move || {
                let starting = starting;
                starting.0.startRunning();
            });
            Ok(Self { session, _frames: taker, _codes: reader })
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        // SAFETY: stopping a session this Camera owns.
        unsafe { self.session.stopRunning() };
    }
}

struct SendSession(Retained<AVCaptureSession>);

// SAFETY: AVCaptureSession is thread safe; Apple documents starting it off the main thread.
unsafe impl Send for SendSession {}

#[allow(deprecated)] // videoRotationAngle needs iOS 17; this app runs from iOS 15.
fn portrait(connection: &AVCaptureConnection) {
    // SAFETY: a property of a live connection.
    unsafe {
        if connection.isVideoOrientationSupported() {
            connection.setVideoOrientation(objc2_av_foundation::AVCaptureVideoOrientation::Portrait);
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; FrameTaker adds no Drop.
    #[unsafe(super(NSObject))]
    #[name = "LoomfoxFrameTaker"]
    #[ivars = Shared]
    struct FrameTaker;

    unsafe impl NSObjectProtocol for FrameTaker {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for FrameTaker {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            // SAFETY: the sample is live for this call; its image buffer is retained here.
            let Some(image) = (unsafe { sample.image_buffer() }) else { return };
            if let Ok(mut feed) = self.ivars().lock() {
                feed.frame = Some(Frame(image));
            }
        }
    }
);

impl FrameTaker {
    fn new(feed: Shared) -> Retained<Self> {
        let this = Self::alloc().set_ivars(feed);
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: as FrameTaker.
    #[unsafe(super(NSObject))]
    #[name = "LoomfoxCodeReader"]
    #[ivars = Shared]
    struct CodeReader;

    unsafe impl NSObjectProtocol for CodeReader {}

    unsafe impl AVCaptureMetadataOutputObjectsDelegate for CodeReader {
        #[unsafe(method(captureOutput:didOutputMetadataObjects:fromConnection:))]
        fn did_output(&self, _output: &AVCaptureMetadataOutput, objects: &NSArray<AVMetadataObject>, _connection: &AVCaptureConnection) {
            for object in objects.iter() {
                let Ok(code) = object.downcast::<AVMetadataMachineReadableCodeObject>() else { continue };
                // SAFETY: a property of a live metadata object.
                let Some(text) = (unsafe { code.stringValue() }) else { continue };
                if let Ok(mut feed) = self.ivars().lock() {
                    feed.code = Some(text.to_string());
                }
            }
        }
    }
);

impl CodeReader {
    fn new(feed: Shared) -> Retained<Self> {
        let this = Self::alloc().set_ivars(feed);
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}
