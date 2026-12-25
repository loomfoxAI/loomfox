use std::rc::Rc;

use gpui::{
    canvas, div, point, prelude::*, px, relative, AnyElement, AnyView, App, BackGestureEvent, BackGesturePhase,
    BoxShadow, Context, FontWeight, Hsla, ScrollHandle, SharedString, Window,
};

use crate::icons::{icon, CHEVRON_LEFT};
use crate::ios::kit::{bar_background, clock, grouped_background, system, text, Motion};
use crate::theme::ActiveTheme;

type BarItem = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One screen in a [`NavStack`]: a title and the view under the navigation bar.
pub struct NavPage {
    title: SharedString,
    view: AnyView,
    large_title: bool,
    grouped: bool,
    trailing: Option<BarItem>,
    leading: Option<BarItem>,
    subtitle: Option<BarItem>,
    footer: Option<BarItem>,
    heading: Option<BarItem>,
    inline_title: bool,
    scroll: ScrollHandle,
}

impl NavPage {
    pub fn new(title: impl Into<SharedString>, view: impl Into<AnyView>) -> Self {
        Self {
            title: title.into(),
            view: view.into(),
            large_title: false,
            grouped: false,
            trailing: None,
            leading: None,
            subtitle: None,
            footer: None,
            heading: None,
            inline_title: true,
            scroll: ScrollHandle::new(),
        }
    }

    /// A 34pt title at the top of the content that scrolls away into the bar, like Settings and
    /// Mail's top screens. Pushed detail screens usually leave it off.
    pub fn large_title(mut self, large: bool) -> Self {
        self.large_title = large;
        self
    }

    /// The grouped background, for pages that hold an `ios::list::List`.
    pub fn grouped(mut self, grouped: bool) -> Self {
        self.grouped = grouped;
        self
    }

    /// A control on the right of the bar, such as an Edit or + button. Built each frame.
    pub fn trailing(mut self, item: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.trailing = Some(Rc::new(item));
        self
    }

    /// A control on the left of the bar of a first page, where a pushed page has Back.
    pub fn leading(mut self, item: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.leading = Some(Rc::new(item));
        self
    }

    /// A line under the large title, scrolling with it.
    pub fn subtitle(mut self, item: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.subtitle = Some(Rc::new(item));
        self
    }

    /// A bar fixed under the content, such as a composer or the page's main buttons.
    pub fn footer(mut self, item: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.footer = Some(Rc::new(item));
        self
    }

    /// What a conversation shows in its bar after a bare Back chevron: who it is with. The
    /// title then only names the page on the next page's Back.
    pub fn heading(mut self, item: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.heading = Some(Rc::new(item));
        self.inline_title = false;
        self
    }

    /// Whether the bar shows the title in its middle. Detail pages whose heading is in the
    /// content leave it off; the title still names the page on the next page's Back.
    pub fn inline_title(mut self, shown: bool) -> Self {
        self.inline_title = shown;
        self
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }
}

/// UINavigationController: a stack of pages with a navigation bar. `push` slides a page in from
/// the right; the back button, `pop`, or a swipe from the left edge takes it off again.
///
/// Pages push further pages through the stack's handle, so build them with it:
///
/// ```ignore
/// let nav = cx.new(|cx| {
///     let stack = cx.entity().downgrade();
///     NavStack::new(NavPage::new("Settings", cx.new(|_| SettingsPage { stack })).large_title(true))
/// });
/// ```
pub struct NavStack {
    pages: Vec<NavPage>,
    /// How far the top page has come in: 0 is off to the right, 1 is in place.
    progress: Motion,
    popping: bool,
    tint: Option<Hsla>,
}

impl NavStack {
    pub fn new(root: NavPage) -> Self {
        Self { pages: vec![root], progress: Motion::new(1.0), popping: false, tint: None }
    }

    /// The color of bar buttons. Defaults to iOS system blue.
    pub fn tint(mut self, color: impl Into<Hsla>) -> Self {
        self.tint = Some(color.into());
        self
    }

    pub fn depth(&self) -> usize {
        self.pages.len()
    }

    pub fn push(&mut self, page: NavPage, cx: &mut Context<Self>) {
        self.finish_pop();
        self.pages.push(page);
        self.progress.jump(0.0);
        self.progress.animate_to(1.0);
        cx.notify();
    }

    pub fn pop(&mut self, cx: &mut Context<Self>) {
        if self.pages.len() > 1 && !self.popping {
            self.popping = true;
            self.progress.animate_to(0.0);
            cx.notify();
        }
    }

    /// Back to the first page, without animating the pages in between.
    pub fn pop_to_root(&mut self, cx: &mut Context<Self>) {
        if self.pages.len() > 2 {
            let top = self.pages.pop().unwrap();
            self.pages.truncate(1);
            self.pages.push(top);
        }
        self.pop(cx);
    }

    /// Slides `page` in straight above the first page, dropping the pages in between, as a deep
    /// link or a notification does: Back then leads to the first page, not to wherever the user was.
    pub fn push_from_root(&mut self, page: NavPage, cx: &mut Context<Self>) {
        self.finish_pop();
        self.pages.truncate(1);
        self.push(page, cx);
    }

    fn finish_pop(&mut self) {
        if self.popping {
            self.popping = false;
            self.pages.pop();
            self.progress.jump(1.0);
        }
    }

    fn on_back_gesture(&mut self, event: &BackGestureEvent, cx: &mut Context<Self>) {
        match event.phase {
            BackGesturePhase::Started | BackGesturePhase::Progressed => {
                self.progress.follow(1.0 - event.progress.clamp(0.0, 1.0), 0.0);
            }
            BackGesturePhase::Committed => {
                self.popping = true;
                self.progress.release(0.0, 0.0);
            }
            BackGesturePhase::Cancelled => self.progress.release(1.0, 0.0),
        }
        cx.notify();
    }

    fn render_page(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let theme = &theme;
        let page = &self.pages[ix];
        let tint = self.tint.unwrap_or_else(system::blue);
        let background = if page.grouped { grouped_background(theme) } else { theme.background };
        let top = crate::ios::kit::safe_area(window, cx).top;
        // How far the content has scrolled under the bar.
        let scrolled = (-page.scroll.offset().y).as_f32().max(0.0);
        // The inline title takes over as the large title scrolls under the bar.
        let inline_title = if !page.inline_title {
            0.0
        } else if page.large_title {
            ((scrolled - 30.0) / 12.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let bar_fill = (scrolled / 10.0).clamp(0.0, 1.0);
        // Loomfox: noted for the Simulator screen tests, once for each title that shows: the
        // bar's while it is visible here, the large one where layout puts it (below).
        if ix + 1 == self.pages.len() && inline_title > 0.5 {
            crate::probe::say(&page.title);
        }
        let back_label: Option<SharedString> = ix.checked_sub(1).map(|prev| {
            let title = &self.pages[prev].title;
            if title.len() > 12 { "Back".into() } else { title.clone() }
        });
        let leading = if ix == 0 { page.leading.as_ref().map(|item| item(window, cx)) } else { None };
        let heading = page.heading.as_ref().map(|item| item(window, cx));
        let bare_back = heading.is_some();
        let back_label = back_label.map(|label| if bare_back { SharedString::default() } else { label });
        let bar_fill = if bare_back { 1.0 } else { bar_fill };

        let bar = div()
            .flex_none()
            .w_full()
            .pt(top)
            .bg(bar_background(theme).opacity(bar_fill * 0.94))
            .border_b(px(0.5))
            .border_color(theme.border.opacity(bar_fill))
            .child(
                div()
                    .relative()
                    .h(px(44.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .child(
                        div().flex_1().flex().pl(px(if leading.is_some() { 8.0 } else { 0.0 })).children(leading).children(back_label.map(|label| {
                            div()
                                .id("nav-back")
                                .h(px(44.0))
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .cursor_pointer()
                                .text_size(px(text::BODY))
                                .text_color(tint)
                                .child(icon(CHEVRON_LEFT).size(px(26.0)).text_color(tint))
                                .child(label)
                                .children(crate::probe::target(|| "nav-back"))
                                .on_click(cx.listener(|this, _, _, cx| this.pop(cx)))
                        })).children(heading),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(88.0))
                            .right(px(88.0))
                            .flex()
                            .justify_center()
                            .text_size(px(text::BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .opacity(inline_title)
                            .child(div().truncate().child(page.title.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .justify_end()
                            .pr(px(8.0))
                            .text_size(px(text::BODY))
                            .text_color(tint)
                            .children(page.trailing.as_ref().map(|item| item(window, cx))),
                    ),
            );

        let content = div()
            .id(("nav-content", ix))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            // Scrolling redraws this view, which recomputes the bar fill and inline title.
            .track_scroll(&page.scroll)
            .when(page.large_title, |this| {
                this.child(
                    div()
                        .px(px(16.0))
                        .pt(px(3.0))
                        .pb(px(8.0))
                        .text_size(px(text::LARGE_TITLE))
                        .line_height(px(41.0))
                        .font_weight(FontWeight::BOLD)
                        .relative()
                        .child(page.title.clone())
                        .children(if ix + 1 == self.pages.len() { crate::probe::shown(page.title.clone()) } else { None }),
                )
            })
            .when_some(page.subtitle.as_ref(), |this, item| this.child(item(window, cx)))
            .child(page.view.clone());
        // Loomfox: the bar's title was worked out from the scroll offset before layout, which
        // pulls the offset back in when the content got shorter (a long list became an empty
        // state). Then the large title shows and so does the bar's: draw again with the offset
        // as laid out.
        let scroll = page.scroll.clone();
        let settle = canvas(
            move |_, window, _| {
                if (-scroll.offset().y).as_f32().max(0.0) != scrolled {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute();
        let footer = page.footer.as_ref().map(|item| item(window, cx));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .text_color(theme.foreground)
            .child(bar)
            .child(content)
            .child(settle)
            .children(footer)
    }
}

impl Render for NavStack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let moving = self.progress.tick(clock(cx));
        if self.popping && !moving && self.progress.is_settled() {
            self.finish_pop();
            // Loomfox: the depth changed while drawing, after a parent that reads it (a tab bar
            // shown only on a first page) already drew this frame. Tell it, so it draws again.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        if moving {
            window.request_animation_frame();
        }
        let p = self.progress.value();
        let top = self.pages.len() - 1;
        let transitioning = top > 0 && p < 1.0;
        // Loomfox: noted for the Simulator screen tests.
        if moving || transitioning {
            crate::probe::moving();
        }

        div()
            .id("nav-stack")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .when(top > 0, |this| {
                this.on_back_gesture(cx.listener(|this, event, _, cx| this.on_back_gesture(event, cx)))
            })
            .when(transitioning, |this| {
                // The page underneath moves a third of the way and dims, like UIKit's parallax.
                let under = self.render_page(top - 1, window, cx);
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w_full()
                        .left(relative(-0.3 * p))
                        .child(under)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .bg(gpui::black().opacity(0.1 * p)),
                        ),
                )
            })
            .child({
                let page = self.render_page(top, window, cx);
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w_full()
                    .left(relative(1.0 - p))
                    .when(transitioning, |this| {
                        this.shadow(vec![BoxShadow {
                            color: gpui::black().opacity(0.12),
                            offset: point(px(-4.0), px(0.0)),
                            blur_radius: px(12.0),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                    })
                    .child(page)
            })
    }
}
