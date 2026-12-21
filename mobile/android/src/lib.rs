//! Loomfox for Android, on gpui-mobile. A launch screen only, until the app's screens are
//! approved.
#![cfg(target_os = "android")]

use std::borrow::Cow;

use gpui::{App, Application, Context, Render, Window, WindowOptions, div, prelude::*, px, rgb};
use gpui_mobile::android::jni;

struct Launch;

impl Render for Launch {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x0a0a0a))
            .text_color(rgb(0xf5f5f4))
            .font_family("Inter")
            .text_size(px(28.))
            .child("Loomfox")
    }
}

fn load_fonts(cx: &App) {
    let fonts = vec![Cow::Borrowed(include_bytes!("../../../app/assets/fonts/Inter-400.ttf").as_slice())];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::error!("failed to load fonts: {error:#}");
    }
}

/// Called by android-activity on its own thread; returns when the app closes.
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("loomfox"),
    );
    jni::install_panic_hook();
    jni::init_platform(&app);
    let Some(platform) = jni::shared_platform() else {
        log::error!("the Android platform didn't start");
        return;
    };
    Application::with_platform(platform.into_rc()).run(|cx| {
        load_fonts(cx);
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Launch)).detach_and_log_err(cx);
    });
}
