//! The pairing screen's camera, from Rust: asks for the camera, starts it, and turns what
//! Scanner.java hands over into a picture GPUI can draw and a code to pair with.

use std::sync::Arc;

use gpui::{App, RenderImage};
use image::{Frame, RgbaImage};

use crate::jvm;

/// What the camera is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    /// Waiting on Android's camera prompt.
    Asking,
    Running,
}

pub struct Scan {
    camera: Camera,
    asked: bool,
    frame: Option<Arc<RenderImage>>,
}

impl Scan {
    pub fn start() -> Self {
        let mut scan = Self { camera: Camera::Asking, asked: false, frame: None };
        scan.poll_access();
        scan
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn frame(&self) -> Option<Arc<RenderImage>> {
        self.frame.clone()
    }

    fn poll_access(&mut self) {
        if self.camera != Camera::Asking {
            return;
        }
        if jvm::camera_allowed() {
            jvm::camera_start();
            self.camera = Camera::Running;
        } else if !self.asked {
            self.asked = true;
            jvm::camera_ask();
        }
    }

    /// Takes the newest frame and any code read. Returns the code, and whether the picture changed.
    pub fn tick(&mut self, cx: &mut App) -> (Option<String>, bool) {
        self.poll_access();
        let mut changed = false;
        if self.camera == Camera::Running
            && let Some((width, height, mut pixels)) = jvm::camera_frame()
        {
            // GPUI draws BGRA.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            if let Some(buffer) = RgbaImage::from_raw(width, height, pixels) {
                let image = Arc::new(RenderImage::new([Frame::new(buffer)]));
                if let Some(old) = self.frame.replace(image) {
                    cx.drop_image(old, None);
                }
                changed = true;
            }
        }
        (jvm::camera_code().or_else(test_code), changed)
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        if self.camera == Camera::Running {
            jvm::camera_stop();
        }
    }
}

/// Debug builds only: a code handed to the app through a file, because the emulator's camera
/// can't be shown a QR code. Written whole, then renamed, so a half-written file is never read:
/// `adb shell "run-as si.loomfox.mobile sh -c 'cat > files/.code && mv files/.code files/test-pair-code'" < code.txt`.
pub fn test_code() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        let dir = gpui_mobile::android::jni::android_app()?.internal_data_path()?;
        let path = dir.join("test-pair-code");
        let text = std::fs::read_to_string(&path).ok().filter(|text| !text.trim().is_empty())?;
        let _ = std::fs::remove_file(&path);
        return Some(text.trim().to_string());
    }
    #[allow(unreachable_code)]
    None
}
