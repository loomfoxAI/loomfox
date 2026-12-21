//! Loomfox for iPhone, on GPUI's own iOS backend. A launch screen only, until the app's
//! screens are approved.

use std::borrow::Cow;

use gpui::{App, Context, Render, Window, WindowOptions, div, prelude::*, px, rgb};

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
        eprintln!("failed to load fonts: {error:#}");
    }
}

fn main() {
    gpui_platform::application().run(|cx| {
        load_fonts(cx);
        #[cfg(target_os = "ios")]
        gpui_platform_ios::ios::set_status_bar_style(gpui_platform_ios::StatusBarContentStyle::Light);
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Launch)).detach_and_log_err(cx);
        cx.activate(true);
    });
}
