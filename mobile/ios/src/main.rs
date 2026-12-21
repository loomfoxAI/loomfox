//! Loomfox for iPhone, on GPUI's own iOS backend. Pairing with the computer comes first; the
//! screens after it follow the Mobile v1 boards.

#[cfg(target_os = "ios")]
mod alerts;
#[cfg(target_os = "ios")]
mod assets;
#[cfg(target_os = "ios")]
mod camera;
#[cfg(target_os = "ios")]
mod keep;
#[cfg(target_os = "ios")]
mod pair;

#[cfg(target_os = "ios")]
fn main() {
    use gpui::{App, WindowOptions, prelude::*};

    fn load_fonts(cx: &App) {
        let fonts = [
            include_bytes!("../../../app/assets/fonts/Inter-400.ttf").as_slice(),
            include_bytes!("../../../app/assets/fonts/Inter-500.ttf").as_slice(),
            include_bytes!("../../../app/assets/fonts/Inter-600.ttf").as_slice(),
        ];
        if let Err(error) = cx.text_system().add_fonts(fonts.into_iter().map(std::borrow::Cow::Borrowed).collect()) {
            eprintln!("failed to load fonts: {error:#}");
        }
    }

    gpui_platform::application().with_assets(assets::Assets).run(|cx| {
        load_fonts(cx);
        gpui_platform_ios::ios::set_status_bar_style(gpui_platform_ios::StatusBarContentStyle::Light);
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(pair::Pairing::new)).detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("Loomfox for iPhone runs on iOS: see run-simulator.sh.");
}
