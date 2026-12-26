//! Loomfox for iPhone, on GPUI's own iOS backend. Pairing with the computer comes first; the
//! screens after it follow the Mobile v1 boards.

// hyuskui's components and theme, copied in with `cargo hyuskui add` and ours to edit.
#[cfg(target_os = "ios")]
mod icons;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
mod theme;
#[cfg(target_os = "ios")]
mod touch;
#[cfg(target_os = "ios")]
mod ui;
#[cfg(target_os = "ios")]
mod alerts;
#[cfg(target_os = "ios")]
mod assets;
#[cfg(target_os = "ios")]
mod camera;
#[cfg(target_os = "ios")]
mod keep;
#[cfg(target_os = "ios")]
mod chats;
mod home;
#[cfg(target_os = "ios")]
mod needs;
#[cfg(target_os = "ios")]
mod push;
#[cfg(target_os = "ios")]
mod pair;
// What each frame shows, for the Simulator screen tests (debug builds only).
mod probe;
#[cfg(target_os = "ios")]
mod remote;
#[cfg(target_os = "ios")]
mod style;
mod tasks;

/// Pairing until a computer is paired, then the app.
#[cfg(target_os = "ios")]
struct Root {
    shown: Shown,
    _subscription: gpui::Subscription,
}

#[cfg(target_os = "ios")]
enum Shown {
    Pairing(gpui::Entity<pair::Pairing>),
    Home(gpui::Entity<home::Home>),
}

#[cfg(target_os = "ios")]
use gpui::AppContext as _;

#[cfg(target_os = "ios")]
impl Root {
    fn new(cx: &mut gpui::Context<Self>) -> Self {
        if keep::computers().is_empty() { Self::pairing(cx) } else { Self::home(cx) }
    }

    fn pairing(cx: &mut gpui::Context<Self>) -> Self {
        let pairing = cx.new(pair::Pairing::new);
        let done = cx.subscribe(&pairing, |this, _, _: &pair::Paired, cx| {
            *this = Self::home(cx);
            cx.notify();
        });
        Self { shown: Shown::Pairing(pairing), _subscription: done }
    }

    fn home(cx: &mut gpui::Context<Self>) -> Self {
        let home = cx.new(home::Home::new);
        let gone = cx.subscribe(&home, |this, _, _: &home::SignedOut, cx| {
            *this = Self::pairing(cx);
            cx.notify();
        });
        Self { shown: Shown::Home(home), _subscription: gone }
    }
}

#[cfg(target_os = "ios")]
impl gpui::Render for Root {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        use gpui::{IntoElement, ParentElement, Styled};
        let shown = match &self.shown {
            Shown::Pairing(pairing) => pairing.clone().into_any_element(),
            Shown::Home(home) => home.clone().into_any_element(),
        };
        probe::begin();
        gpui::div().size_full().font_family("Inter").child(shown).children(probe::end())
    }
}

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
        theme::init(cx);
        ui::haptics::init(ios::haptics::Taptic::new(), cx);
        gpui_platform_ios::ios::set_status_bar_style(gpui_platform_ios::StatusBarContentStyle::Light);
        cx.open_window(WindowOptions::default(), |window, cx| {
            probe::listen(window, cx);
            cx.new(Root::new)
        }).detach_and_log_err(cx);
        cx.activate(true);
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            push::start(mtm);
        }
    });
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("Loomfox for iPhone runs on iOS: see run-simulator.sh.");
}
