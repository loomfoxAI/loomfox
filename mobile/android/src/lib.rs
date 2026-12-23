//! Loomfox for Android, on gpui-mobile, built from hyuskui's Android set (src/android, src/ui,
//! copied in with `cargo hyuskui add`). Pairing with the computer comes first; the screens after
//! it follow the canvas Mobile v1 boards. Dark only, Inter only.
#![cfg(target_os = "android")]

// Copied in from the hyuskui registry; kept as the registry has it, apart from the theme's
// colours, the kit's font and colours, and a label size on Button.
#[allow(clippy::collapsible_if, clippy::type_complexity, clippy::wrong_self_convention, clippy::new_ret_no_self)]
mod android;
mod icons;
#[allow(clippy::collapsible_if)]
mod theme;
#[allow(dead_code, clippy::collapsible_if, clippy::type_complexity, clippy::wrong_self_convention, clippy::new_ret_no_self)]
mod touch;
#[allow(clippy::collapsible_if, clippy::type_complexity, clippy::wrong_self_convention, clippy::new_ret_no_self)]
mod ui;

mod jvm;
mod keep;
mod pair;
mod scan;
mod style;

use std::borrow::Cow;

use gpui::{App, Application, Context, Entity, Render, Window, WindowOptions, div, prelude::*};
use gpui_mobile::android::jni;

/// The window's root: pairing until a computer is paired.
struct Root {
    pairing: Entity<pair::Pairing>,
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        let pairing = cx.new(pair::Pairing::new);
        Self { pairing }
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().font_family("Inter").child(self.pairing.clone())
    }
}

fn load_fonts(cx: &App) {
    let fonts = [
        include_bytes!("../../../app/assets/fonts/Inter-400.ttf").as_slice(),
        include_bytes!("../../../app/assets/fonts/Inter-500.ttf").as_slice(),
        include_bytes!("../../../app/assets/fonts/Inter-600.ttf").as_slice(),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts.into_iter().map(Cow::Borrowed).collect()) {
        log::error!("failed to load fonts: {error:#}");
    }
}

/// Light icons on the dark page, in the status bar and Android's navigation bar.
fn dark_system_bars() {
    gpui_mobile::set_system_chrome_with_navigation_bar_style(
        &gpui_mobile::SystemChromeStyle { status_bar_style: gpui_mobile::StatusBarContentStyle::Light, ..Default::default() },
        gpui_mobile::StatusBarContentStyle::Light,
    );
}

/// Called by android-activity on its own thread; returns when the app closes.
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("loomfox"));
    jni::install_panic_hook();
    jni::init_platform(&app);
    let Some(platform) = jni::shared_platform() else {
        log::error!("the Android platform didn't start");
        return;
    };
    Application::with_platform(platform.into_rc()).run(|cx| {
        load_fonts(cx);
        theme::init(cx);
        dark_system_bars();
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(Root::new)).detach_and_log_err(cx);
    });
}
