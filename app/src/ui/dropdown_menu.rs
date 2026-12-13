use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};

use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, relative, svg, Animation,
    AnimationExt, AnyElement, App, BoxShadow, Bounds, ClickEvent, ElementId, FocusHandle,
    FontWeight, Hsla, KeyDownEvent, Keystroke, Pixels, Point, SharedString, Size, Window,
};

use crate::icons::{ARROW_BIG_UP, CHECK, CHEVRON_RIGHT, CHEVRON_UP, COMMAND, CORNER_DOWN_LEFT, DELETE, OPTION};
use crate::theme::{focus_visible, mark_overlay, ActiveTheme, FocusRing, OverlayHost, Theme};
use crate::ui::popover::{
    animate_overlay, animation_clock, ease, focus_when_mounted, placement, Align, Presence, Side,
    Transition, SLIDE_IN,
};

type SelectHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type OpenChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App) + 'static>;
/// Runs a row's selection, from a click or from Enter.
type KeySelect = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// shadcn's menus animate in and out over `duration-100`, faster than a popover.
pub(crate) const MENU_TRANSITION: Transition = Transition {
    enter: Duration::from_millis(100),
    exit: Duration::from_millis(100),
    easing: ease,
};

/// Content never touches the window edge.
const WINDOW_MARGIN: Pixels = px(8.0);
/// `tracking-widest` on 12px shortcut text.
const SHORTCUT_TRACKING: Pixels = px(1.2);

#[derive(Clone, Copy, PartialEq)]
enum Indicator {
    Check(bool),
    Radio(bool),
}

/// One clickable row. Selecting it runs `on_select` and closes the menu.
pub struct MenuItem {
    label: SharedString,
    shortcut: Option<SharedString>,
    icon: Option<MenuIcon>,
    indicator: Option<Indicator>,
    close_on_select: Option<bool>,
    disabled: bool,
    destructive: bool,
    inset: bool,
    padding: Option<Pixels>,
    gap: Option<Pixels>,
    muted: bool,
    on_select: Option<SelectHandler>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            shortcut: None,
            icon: None,
            indicator: None,
            close_on_select: None,
            disabled: false,
            destructive: false,
            inset: false,
            padding: None,
            gap: None,
            muted: false,
            on_select: None,
        }
    }

    /// Overrides the row's padding on every side, for taller rows such as a team switcher's
    /// (shadcn's `p-2` around a 24px logo box makes rows 40px apart).
    pub fn padding(mut self, padding: impl Into<Pixels>) -> Self {
        self.padding = Some(padding.into());
        self
    }

    /// Overrides the gap between the row's icon, label and shortcut (6px by default).
    pub fn gap(mut self, gap: impl Into<Pixels>) -> Self {
        self.gap = Some(gap.into());
        self
    }

    /// Draws the label in the muted color, even while highlighted, like a secondary action
    /// such as "Add team".
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Right-aligned hint such as "⌘S". Display only: bind the keys in your app.
    pub fn shortcut(mut self, shortcut: impl Into<SharedString>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// An icon before the label. Size it to 16px and give it a color (the foreground, or the
    /// destructive color on a destructive item): GPUI doesn't pass the text color down to SVGs.
    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(MenuIcon::Element(icon.into_any_element()));
        self
    }

    /// An icon before the label from SVG bytes, such as `icons::USER`. The menu draws it at 16px
    /// in the row's color, so it follows the highlight like shadcn's `[svg]` children.
    pub fn icon_svg(mut self, data: &'static [u8]) -> Self {
        self.icon = Some(MenuIcon::Svg(data));
        self
    }

    /// Makes this a checkbox item that shows a check mark while `checked`. Flip your value
    /// in `on_select`. The menu stays open so several options can be toggled.
    pub fn checked(mut self, checked: bool) -> Self {
        self.indicator = Some(Indicator::Check(checked));
        self
    }

    /// Makes this a radio item that shows a check while `selected`. Give each option in a group
    /// its own item and set your value in `on_select`. The menu stays open, as with
    /// checkbox items.
    pub fn radio(mut self, selected: bool) -> Self {
        self.indicator = Some(Indicator::Radio(selected));
        self
    }

    /// Whether selecting the item closes the menu. Defaults to `true`, or `false` for
    /// `checked` and `radio` items.
    pub fn close_on_select(mut self, close: bool) -> Self {
        self.close_on_select = Some(close);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Red text, for actions like "Delete".
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// Indents the label to line up with items that have an icon or check mark.
    pub fn inset(mut self, inset: bool) -> Self {
        self.inset = inset;
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

/// A row that opens a nested menu to its right on hover. Build its rows the same way as the
/// menu's own.
pub struct Submenu {
    label: SharedString,
    icon: Option<MenuIcon>,
    width: Option<Pixels>,
    entries: Vec<MenuEntry>,
}

impl Submenu {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            width: None,
            entries: Vec::new(),
        }
    }

    /// An icon before the label, as with [`MenuItem::icon`].
    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(MenuIcon::Element(icon.into_any_element()));
        self
    }

    /// An icon drawn in the row's color, as with [`MenuItem::icon_svg`].
    pub fn icon_svg(mut self, data: &'static [u8]) -> Self {
        self.icon = Some(MenuIcon::Svg(data));
        self
    }

    /// A fixed width for the nested panel. By default it fits its rows.
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.width = Some(width.into());
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// A non-interactive heading.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(MenuEntry::Label(label.into()));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// A further nested menu.
    pub fn submenu(mut self, submenu: Submenu) -> Self {
        self.entries.push(MenuEntry::Submenu(submenu));
        self
    }
}

/// A row's icon: an element drawn as given, or SVG bytes the menu tints.
enum MenuIcon {
    Element(AnyElement),
    Svg(&'static [u8]),
}

impl MenuIcon {
    fn render(self, color: Hsla) -> AnyElement {
        match self {
            MenuIcon::Element(element) => element,
            MenuIcon::Svg(data) => svg().data(data).flex_none().size(px(16.0)).text_color(color).into_any_element(),
        }
    }
}

/// One row the keyboard can reach, recorded each frame by the list that draws it.
struct NavEntry {
    ix: usize,
    label: SharedString,
    enabled: bool,
    submenu: bool,
    /// Whether choosing it closes the menu.
    closes: bool,
    select: Option<KeySelect>,
}

/// The rows of a menu. Context menu and menubar render the same list.
pub enum MenuEntry {
    Item(MenuItem),
    Label(SharedString),
    Separator,
    Submenu(Submenu),
}

/// Which submenu of one menu level is open, and where its panel was painted. A submenu
/// panel hangs outside its menu's bounds, so the menu checks [`SubmenuTracker::contains`]
/// before treating a click as outside. Keep one per open menu across frames.
#[derive(Default)]
pub struct SubmenuTracker {
    open: Cell<Option<usize>>,
    area: Cell<Option<Bounds<Pixels>>>,
    children: RefCell<HashMap<usize, Rc<SubmenuTracker>>>,
    /// The submenu that just closed and when, so it can animate out.
    closing: Cell<Option<(usize, Duration)>>,
    /// Whether the menu this tracker belongs to was open last frame.
    menu_open: Cell<bool>,
    /// The highlighted row of this level, set by the pointer or the keyboard.
    highlight: Cell<Option<usize>>,
    /// Whether the next draw highlights the first enabled row, after the keyboard opened it.
    focus_first: Cell<bool>,
    nav: RefCell<Vec<NavEntry>>,
    /// Characters typed in a row for typeahead, the highlight when the run began, and when the
    /// last one came.
    typeahead: RefCell<(String, Option<usize>, Duration)>,
}

impl SubmenuTracker {
    /// Whether `position` is over an open submenu panel at any depth.
    pub fn contains(&self, position: Point<Pixels>) -> bool {
        let Some(open) = self.open.get() else {
            return false;
        };
        self.area.get().is_some_and(|area| area.contains(&position))
            || self.children.borrow().get(&open).is_some_and(|child| child.contains(position))
    }

    /// Closes every submenu, e.g. when the menu itself closes.
    pub fn reset(&self) {
        self.open.set(None);
        self.area.set(None);
        self.closing.set(None);
        self.highlight.set(None);
        self.focus_first.set(false);
        self.typeahead.borrow_mut().0.clear();
        self.children.borrow_mut().clear();
    }

    /// Highlights the row the pointer entered, or clears the highlight when it leaves that row.
    /// Entering a plain row also closes an open submenu, and entering a submenu row opens it.
    /// Returns whether anything changed.
    fn hover_row(&self, ix: usize, hovered: bool, plain: bool, cx: &App) -> bool {
        if !hovered {
            if self.highlight.get() == Some(ix) {
                self.highlight.set(None);
                return true;
            }
            return false;
        }
        let changed = self.highlight.replace(Some(ix)) != Some(ix);
        let opened = self.set_open(if plain { None } else { Some(ix) }, cx);
        changed || opened
    }

    /// Highlights the first enabled row on the next draw, for a menu opened from the keyboard.
    pub(crate) fn highlight_first(&self) {
        self.focus_first.set(true);
    }

    /// Closes every submenu when the menu opens again, so one left open when it closed fades
    /// out with the menu instead of vanishing first.
    pub fn track_menu_open(&self, open: bool) {
        if open && !self.menu_open.get() {
            self.reset();
        }
        self.menu_open.set(open);
    }

    /// Returns whether anything changed, so callers only redraw when needed.
    fn set_open(&self, open: Option<usize>, cx: &App) -> bool {
        if self.open.get() == open {
            return false;
        }
        if let Some(previous) = self.open.get() {
            if let Some(child) = self.children.borrow().get(&previous) {
                child.reset();
            }
            if !cx.reduce_motion() {
                self.closing.set(Some((previous, animation_clock(cx))));
            }
        }
        self.open.set(open);
        self.area.set(None);
        true
    }

    fn child(&self, ix: usize) -> Rc<SubmenuTracker> {
        self.children.borrow_mut().entry(ix).or_default().clone()
    }
}

/// The three menus share their rows but differ in a few details.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MenuKind {
    Dropdown,
    Context,
    Menubar,
}

impl MenuKind {
    /// How far a submenu sits below its row's top: Base UI's `alignOffset`.
    fn submenu_offset(self) -> Pixels {
        match self {
            MenuKind::Context => px(4.0),
            MenuKind::Dropdown | MenuKind::Menubar => px(-3.0),
        }
    }

    /// The `min-w-*` of a menu that is as wide as its trigger: `min-w-32`, or the menubar's
    /// `min-w-36`.
    fn min_width(self) -> Pixels {
        match self {
            MenuKind::Menubar => px(144.0),
            _ => px(128.0),
        }
    }

    /// A submenu fits its rows but is never narrower than this.
    fn submenu_min_width(self) -> Pixels {
        match self {
            MenuKind::Dropdown => px(96.0),
            MenuKind::Context => px(144.0),
            MenuKind::Menubar => px(128.0),
        }
    }

    /// The context menu's submenu reuses its content classes, whose `shadow-md` wins over
    /// the submenu's `shadow-lg`; the others measure `shadow-lg`.
    fn submenu_shadow_lg(self) -> bool {
        self != MenuKind::Context
    }
}

#[derive(Clone, Copy)]
struct MenuColors {
    foreground: Hsla,
    popover: Hsla,
    popover_fg: Hsla,
    accent: Hsla,
    accent_fg: Hsla,
    muted_fg: Hsla,
    border: Hsla,
    destructive: Hsla,
    destructive_bg: Hsla,
}

impl MenuColors {
    fn new(theme: &Theme) -> Self {
        // A destructive row's highlight is `bg-destructive/10`, `/20` in dark mode. The theme
        // has no dark flag, so a dark page background stands in for it.
        let dark = theme.background.l < 0.5;
        Self {
            foreground: theme.foreground,
            // shadcn's `--popover` is the same color as `--card` in both themes.
            popover: theme.card,
            popover_fg: theme.card_foreground,
            accent: theme.accent,
            accent_fg: theme.accent_foreground,
            muted_fg: theme.muted_foreground,
            border: theme.border,
            destructive: theme.destructive,
            destructive_bg: theme.destructive.opacity(if dark { 0.2 } else { 0.1 }),
        }
    }
}

/// Which shadcn style a dropdown menu draws in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuStyle {
    /// base-nova, the docs' current style.
    #[default]
    Nova,
    /// new-york-v4, for blocks built on it, as live renders them: a 1px border instead of the
    /// ring, `px-2 py-1.5` rows with a `gap-2` and `rounded-sm` corners, and labels padded the
    /// same way.
    NewYork,
}

#[derive(Clone, Copy)]
struct Radii {
    /// The panel's `rounded-lg`, as live renders new-york blocks too.
    panel: Pixels,
    /// A row's `rounded-md` (new-york: `rounded-sm`).
    row: Pixels,
    new_york: bool,
}

impl Radii {
    fn new(style: MenuStyle, theme: &Theme) -> Self {
        match style {
            MenuStyle::Nova => Self { panel: theme.radius_lg(), row: theme.radius_md(), new_york: false },
            MenuStyle::NewYork => Self { panel: theme.radius_lg(), row: theme.radius_sm(), new_york: true },
        }
    }
}

/// A menu panel: `bg-popover rounded-lg p-1 ring-1 ring-foreground/10` with `shadow-md`, or
/// `shadow-lg` for a submenu. The ring is drawn as a shadow so it takes no room, as in CSS.
fn panel(colors: MenuColors, radius: Pixels, shadow_lg: bool, new_york: bool) -> gpui::Div {
    let shadow = |y: f32, blur: f32, spread: f32, color: Hsla| BoxShadow {
        color,
        offset: point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    };
    let black = gpui::black().opacity(0.1);
    // new-york draws a real `border` instead of nova's ring.
    let mut shadows = if new_york { Vec::new() } else { vec![shadow(0.0, 0.0, 1.0, colors.foreground.opacity(0.1))] };
    if shadow_lg {
        shadows.extend([shadow(10.0, 15.0, -3.0, black), shadow(4.0, 6.0, -4.0, black)]);
    } else {
        shadows.extend([shadow(4.0, 6.0, -1.0, black), shadow(2.0, 4.0, -2.0, black)]);
    }
    crate::ui::popover::ui_font(div())
        .rounded(radius)
        .bg(colors.popover)
        .text_color(colors.popover_fg)
        .when(new_york, |this| this.border_1().border_color(colors.border))
        .shadow(shadows)
}

/// The key symbols Geist has no glyph for, drawn as 12px icons as `Kbd` draws them (its
/// mapping is private, so it is repeated here), plus Backspace.
fn key_symbol(ch: char) -> Option<&'static [u8]> {
    match ch {
        '⌘' => Some(COMMAND),
        '⇧' => Some(ARROW_BIG_UP),
        '⌥' => Some(OPTION),
        '⌃' => Some(CHEVRON_UP),
        '⏎' | '↵' => Some(CORNER_DOWN_LEFT),
        '⌫' => Some(DELETE),
        _ => None,
    }
}

/// A shortcut in `tracking-widest`. GPUI has no letter spacing, so each character is laid out on
/// its own with the spacing between, and after the last one as CSS adds it.
fn shortcut_keys(text: SharedString, color: Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(SHORTCUT_TRACKING)
        .pr(SHORTCUT_TRACKING)
        .children(text.chars().map(|ch| match key_symbol(ch) {
            Some(data) => svg().data(data).flex_none().size(px(12.0)).text_color(color).into_any_element(),
            None => div().child(SharedString::from(ch.to_string())).into_any_element(),
        }))
}

/// Renders `entries` as a padded column. `close` runs after an item's own handler.
/// Submenus open on hover only when the list is redrawn with the same tracker, so prefer
/// [`DropdownMenu`] or the context menu, which keep one; see [`menu_list_with_submenus`].
pub fn menu_list(entries: Vec<MenuEntry>, close: Option<OpenChangeHandler>, cx: &App) -> impl IntoElement {
    menu_list_with_submenus(entries, close, Rc::default(), cx)
}

/// [`menu_list`] with a [`SubmenuTracker`] that the caller keeps across frames.
pub fn menu_list_with_submenus(
    entries: Vec<MenuEntry>,
    close: Option<OpenChangeHandler>,
    submenus: Rc<SubmenuTracker>,
    cx: &App,
) -> impl IntoElement {
    styled_list(MenuKind::Dropdown, entries, close, submenus, cx)
}

/// The rows as `kind` draws them.
pub(crate) fn styled_list(
    kind: MenuKind,
    entries: Vec<MenuEntry>,
    close: Option<OpenChangeHandler>,
    submenus: Rc<SubmenuTracker>,
    cx: &App,
) -> gpui::Div {
    styled_list_in(MenuStyle::Nova, kind, entries, close, submenus, cx)
}

fn styled_list_in(
    style: MenuStyle,
    kind: MenuKind,
    entries: Vec<MenuEntry>,
    close: Option<OpenChangeHandler>,
    submenus: Rc<SubmenuTracker>,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let (colors, radii) = (MenuColors::new(theme), Radii::new(style, theme));
    entry_list(kind, entries, close, submenus, colors, radii, animation_clock(cx), "dropdown-item-")
}

/// A whole menu panel holding `entries`, for the components in this family.
pub(crate) fn menu_panel(
    style: MenuStyle,
    kind: MenuKind,
    entries: Vec<MenuEntry>,
    close: Option<OpenChangeHandler>,
    submenus: Rc<SubmenuTracker>,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let radii = Radii::new(style, theme);
    panel(MenuColors::new(theme), radii.panel, false, radii.new_york)
        .child(styled_list_in(style, kind, entries, close, submenus, cx))
}

#[allow(clippy::too_many_arguments)]
fn entry_list(
    kind: MenuKind,
    entries: Vec<MenuEntry>,
    close: Option<OpenChangeHandler>,
    submenus: Rc<SubmenuTracker>,
    colors: MenuColors,
    radii: Radii,
    now: Duration,
    // The click checks' name for each row: a submenu's rows are "dropdown-sub-N".
    probe: &'static str,
) -> gpui::Div {
    // The first enabled row takes the highlight when the keyboard opened this level.
    if submenus.focus_first.take() {
        let first = entries.iter().enumerate().find_map(|(ix, entry)| match entry {
            MenuEntry::Item(item) if !item.disabled => Some(ix),
            MenuEntry::Submenu(_) => Some(ix),
            _ => None,
        });
        submenus.highlight.set(first);
    }
    let highlight = submenus.highlight.get();
    let mut nav = Vec::new();
    // `gap-1.5 rounded-md px-1.5 py-1 text-sm`; rows grow if a label wraps.
    // new-york: `gap-2 rounded-sm px-2 py-1.5`.
    let (pad_x, pad_y, gap) = if radii.new_york { (px(8.0), px(6.0), px(8.0)) } else { (px(6.0), px(4.0), px(6.0)) };
    let row = |id: ElementId| {
        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .gap(gap)
            .px(pad_x)
            .py(pad_y)
            .rounded(radii.row)
            .text_sm()
            .line_height(px(20.0))
    };

    let rows: Vec<AnyElement> = entries
        .into_iter()
        .enumerate()
        .map(|(ix, entry)| match entry {
            MenuEntry::Label(label) => div()
                .px(pad_x)
                .py(pad_y)
                .font_weight(FontWeight::MEDIUM)
                .map(|this| match kind {
                    // The menubar's label is body text: `text-sm font-medium`.
                    MenuKind::Menubar => this.text_sm().line_height(px(20.0)),
                    _ => this.text_xs().line_height(px(16.0)).text_color(colors.muted_fg),
                })
                .child(label)
                .into_any_element(),
            MenuEntry::Separator => div()
                .mx(px(-4.0))
                .my_1()
                .h(px(1.0))
                .bg(colors.border)
                .into_any_element(),
            MenuEntry::Item(item) => {
                let disabled = item.disabled;
                let destructive = item.destructive;
                let close_on_select = item.close_on_select.unwrap_or(item.indicator.is_none());
                let close = close.clone().filter(|_| close_on_select);
                let on_select = item.on_select.clone();
                let select: KeySelect = Rc::new(move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                    if let Some(on_select) = &on_select {
                        on_select(event, window, cx);
                    }
                    if let Some(close) = &close {
                        close(&false, window, cx);
                    }
                });
                nav.push(NavEntry {
                    ix,
                    label: item.label.clone(),
                    enabled: !disabled,
                    submenu: false,
                    closes: close_on_select,
                    select: Some(select.clone()),
                });
                // Pointer and keyboard share one highlight, like Base UI's: `focus:bg-accent`.
                let highlighted = !disabled && highlight == Some(ix);
                let fg = match (destructive, highlighted) {
                    (true, _) => Some(colors.destructive),
                    (false, true) => Some(colors.accent_fg),
                    (false, false) => None,
                };
                let icon_color = if destructive { colors.destructive } else { fg.unwrap_or(colors.popover_fg) };
                // The menubar marks checked rows on the left, the other menus on the right.
                let indicator_left = kind == MenuKind::Menubar;
                let indicator = item.indicator.map(|indicator| {
                    let shown = match indicator {
                        Indicator::Check(checked) => checked,
                        // shadcn marks the chosen option of a group with a check too.
                        Indicator::Radio(selected) => selected,
                    };
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .map(|this| if indicator_left { this.left(px(6.0)) } else { this.right(px(8.0)) })
                        .flex()
                        .items_center()
                        .when(shown, |this| {
                            this.child(svg().data(CHECK).size(px(16.0)).text_color(fg.unwrap_or(colors.popover_fg)))
                        })
                });
                let shortcut_color = if highlighted && !destructive { colors.accent_fg } else { colors.muted_fg };
                let hover = submenus.clone();
                let muted_label = item.muted.then_some(colors.muted_fg);
                row(("menu-item", ix).into())
                    .when_some(item.padding, |this, padding| this.p(padding))
                    .when_some(item.gap, |this, gap| this.gap(gap))
                    .when(item.inset || (indicator_left && indicator.is_some()), |this| this.pl(px(28.0)))
                    .when(indicator.is_some() && !indicator_left, |this| this.pr(px(32.0)))
                    .when(highlighted, |this| {
                        this.bg(if destructive { colors.destructive_bg } else { colors.accent })
                    })
                    .when_some(fg, |this, color| this.text_color(color))
                    .when(disabled, |this| this.opacity(0.5))
                    .when(!disabled, |this| {
                        this.on_hover(move |hovered, window, cx| {
                            if hover.hover_row(ix, *hovered, true, cx) {
                                window.refresh();
                            }
                        })
                        .on_click(move |event, window, cx| select(event, window, cx))
                    })
                    .children(item.icon.map(|icon| icon.render(icon_color)))
                    .child(div().min_w_0().when_some(muted_label, |this, color| this.text_color(color)).child(item.label))
                    .when_some(item.shortcut, |this, shortcut| {
                        this.child(
                            shortcut_keys(shortcut, shortcut_color)
                                .ml_auto()
                                .flex_none()
                                .text_xs()
                                .line_height(px(16.0))
                                .text_color(shortcut_color),
                        )
                    })
                    .children(indicator)
                    .into_any_element()
            }
            MenuEntry::Submenu(submenu) => {
                nav.push(NavEntry {
                    ix,
                    label: submenu.label.clone(),
                    enabled: true,
                    submenu: true,
                    closes: false,
                    select: None,
                });
                let open = submenus.open.get() == Some(ix);
                let active = open || highlight == Some(ix);
                // How far a submenu that just closed is through its exit, if it still is.
                let exit = MENU_TRANSITION.exit;
                let closing = submenus
                    .closing
                    .get()
                    .filter(|(closed, _)| *closed == ix && !open)
                    .map(|(_, since)| now.saturating_sub(since).as_secs_f32() / exit.as_secs_f32())
                    .filter(|progress| *progress < 1.0);
                let panel = (open || closing.is_some()).then(|| {
                    let area = submenus.clone();
                    let body = panel(colors, radii.panel, kind.submenu_shadow_lg(), radii.new_york)
                        .when(open, |this| this.occlude())
                        .map(|this| match submenu.width {
                            Some(width) => this.w(width),
                            None => this.min_w(kind.submenu_min_width()),
                        })
                        .child(entry_list(
                            kind,
                            submenu.entries,
                            close.clone(),
                            submenus.child(ix),
                            colors,
                            radii,
                            now,
                            "dropdown-sub-",
                        ));
                    let body = match closing {
                        // fade-out-0 zoom-out-95: fades while drifting back toward its row.
                        Some(progress) => {
                            let t = ease(progress);
                            body.opacity(1.0 - t)
                                .left(-px(4.0) * t)
                                // `entry_list` has no window, so the panel asks for its own
                                // frames until the exit is over.
                                .child(
                                    canvas(|_, window, _| window.request_animation_frame(), |_, _, _, _| {})
                                        .absolute()
                                        .size_0(),
                                )
                                .into_any_element()
                        }
                        // fade-in-0 zoom-in-95 slide-in-from-left-2, replayed on each mount.
                        None => body
                            .with_animation(
                                ("submenu-in", ix),
                                Animation::new(MENU_TRANSITION.enter).with_easing(ease),
                                |body, t| body.opacity(t).left(-SLIDE_IN * (1.0 - t)),
                            )
                            .into_any_element(),
                    };
                    // Base UI opens a submenu flush against its row's right edge, so it overlaps
                    // the parent panel's padding.
                    div()
                        .absolute()
                        .top(kind.submenu_offset())
                        .left(relative(1.0))
                        .when(open, |this| {
                            this.on_children_prepainted(move |bounds, _, _| {
                                area.area.set(bounds.first().copied());
                            })
                        })
                        .child(body)
                });
                let fg = if active { colors.accent_fg } else { colors.popover_fg };
                let hover = submenus.clone();
                let click = submenus.clone();
                row(("menu-submenu", ix).into())
                    .when(active, |this| this.bg(colors.accent).text_color(colors.accent_fg))
                    .on_hover(move |hovered, window, cx| {
                        if hover.hover_row(ix, *hovered, false, cx) {
                            window.refresh();
                        }
                    })
                    // A click opens it too, for pointers that can't hover.
                    .on_click(move |_, window, cx| {
                        if click.set_open(Some(ix), cx) {
                            window.refresh();
                        }
                    })
                    .children(submenu.icon.map(|icon| icon.render(fg)))
                    .child(div().min_w_0().child(submenu.label))
                    .child(svg().data(CHEVRON_RIGHT).ml_auto().flex_none().size(px(16.0)).text_color(fg))
                    .children(panel)
                    .into_any_element()
            }
        })
        .collect();
    *submenus.nav.borrow_mut() = nav;

    div()
        .flex()
        .flex_col()
        .p_1()
        .on_children_prepainted(move |bounds, _, _| crate::probe::record_all(probe, &bounds))
        .children(rows)
}

/// What a key press in an open menu asks its host to do beyond the menu itself.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MenuKey {
    /// The key moved the highlight or opened a submenu: redraw.
    Handled,
    /// An item was chosen with Enter or Space; true if that closed the menu.
    Selected(bool),
    /// Left or Right past the menu's edge, for the menubar to move to a neighbor.
    Step(isize),
    Ignored,
}

/// Base UI's menu keyboard: Up and Down move the highlight over enabled rows and wrap around,
/// Home and End jump to the ends, Right opens a submenu on its first row, Left closes it, and
/// Enter or Space chooses the highlighted row. Keys go to the deepest level the highlight is in.
pub(crate) fn menu_key(root: &Rc<SubmenuTracker>, keystroke: &Keystroke, window: &mut Window, cx: &mut App) -> MenuKey {
    let key = keystroke.key.as_str();
    let mut path = vec![root.clone()];
    loop {
        let level = path.last().unwrap().clone();
        let Some(open) = level.open.get() else { break };
        let child = level.child(open);
        if child.highlight.get().is_none() {
            break;
        }
        path.push(child);
    }
    let level = path.last().unwrap().clone();
    if let Some(ch) = typed_char(keystroke) {
        return typeahead(&level, ch, cx);
    }
    let nav: Vec<(usize, bool, Option<KeySelect>, bool)> = level
        .nav
        .borrow()
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| (entry.ix, entry.submenu, entry.select.clone(), entry.closes))
        .collect();
    let current = level.highlight.get().and_then(|ix| nav.iter().position(|entry| entry.0 == ix));
    let move_to = |pos: usize| {
        let ix = nav[pos].0;
        level.highlight.set(Some(ix));
        if level.open.get().is_some_and(|open| open != ix) {
            level.set_open(None, cx);
        }
        MenuKey::Handled
    };
    match key {
        "down" | "up" if !nav.is_empty() => {
            let len = nav.len();
            let pos = match (current, key) {
                (None, "down") => 0,
                (None, _) => len - 1,
                (Some(pos), "down") => (pos + 1) % len,
                (Some(pos), _) => (pos + len - 1) % len,
            };
            move_to(pos)
        }
        "home" if !nav.is_empty() => move_to(0),
        "end" if !nav.is_empty() => move_to(nav.len() - 1),
        "right" | "enter" | "space" if current.is_some_and(|pos| nav[pos].1) => {
            let ix = nav[current.unwrap()].0;
            level.set_open(Some(ix), cx);
            level.child(ix).focus_first.set(true);
            MenuKey::Handled
        }
        "enter" | "space" => match current.and_then(|pos| nav[pos].2.clone().map(|select| (select, nav[pos].3))) {
            Some((select, closes)) => {
                select(&ClickEvent::default(), window, cx);
                MenuKey::Selected(closes)
            }
            None => MenuKey::Ignored,
        },
        "left" if path.len() > 1 => {
            let parent = &path[path.len() - 2];
            let ix = parent.open.get();
            parent.set_open(None, cx);
            parent.highlight.set(ix);
            MenuKey::Handled
        }
        "left" => MenuKey::Step(-1),
        "right" => MenuKey::Step(1),
        _ => MenuKey::Ignored,
    }
}

/// How long a pause ends a typeahead run, as in Base UI.
const TYPEAHEAD_RESET: Duration = Duration::from_millis(500);

/// The printable character a key press types, if any, for typeahead.
fn typed_char(keystroke: &Keystroke) -> Option<char> {
    let modifiers = &keystroke.modifiers;
    if modifiers.control || modifiers.platform || modifiers.alt || modifiers.function {
        return None;
    }
    let mut chars = keystroke.key_char.as_deref()?.chars();
    let ch = chars.next()?;
    (chars.next().is_none() && !ch.is_whitespace() && !ch.is_control()).then_some(ch)
}

/// Base UI's typeahead: characters typed within half a second build a prefix, and the next
/// enabled row after the run's start whose label begins with it takes the highlight. Typing the
/// same letter again cycles through the rows that start with it.
fn typeahead(level: &SubmenuTracker, ch: char, cx: &App) -> MenuKey {
    let now = animation_clock(cx);
    let highlight = level.highlight.get();
    let (query, start) = {
        let mut state = level.typeahead.borrow_mut();
        if now.saturating_sub(state.2) > TYPEAHEAD_RESET {
            state.0.clear();
            state.1 = highlight;
        }
        state.0.extend(ch.to_lowercase());
        state.2 = now;
        let repeated = state.0.chars().all(|c| Some(c) == state.0.chars().next());
        if repeated {
            // Cycling starts after the row highlighted now.
            state.1 = highlight;
            (state.0.chars().next().unwrap().to_string(), highlight)
        } else {
            (state.0.clone(), state.1)
        }
    };
    let nav = level.nav.borrow();
    let rows: Vec<(usize, String)> = nav
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| (entry.ix, entry.label.to_lowercase()))
        .collect();
    if rows.is_empty() {
        return MenuKey::Ignored;
    }
    let from = start.and_then(|ix| rows.iter().position(|row| row.0 == ix)).map_or(0, |pos| pos + 1);
    let found = (0..rows.len())
        .map(|offset| &rows[(from + offset) % rows.len()])
        .find(|row| row.1.starts_with(&query));
    match found {
        Some(&(ix, _)) => {
            level.highlight.set(Some(ix));
            if level.open.get().is_some_and(|open| open != ix) {
                level.set_open(None, cx);
            }
            MenuKey::Handled
        }
        // A key that matches nothing is still the menu's, so it doesn't reach the page.
        None => MenuKey::Handled,
    }
}

/// Moves to the neighboring menu of a menubar: -1 for the previous one, 1 for the next.
pub(crate) type StepHandler = Rc<dyn Fn(isize, &mut Window, &mut App) + 'static>;

/// The key handler for an open menu panel: [`menu_key`] plus Escape, which closes the menu.
/// Focus goes back to `trigger` when the keyboard closes the menu.
pub(crate) fn panel_keys(
    submenus: Rc<SubmenuTracker>,
    close: Option<OpenChangeHandler>,
    step: Option<StepHandler>,
    trigger: Option<FocusHandle>,
) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        let refocus = |window: &mut Window, cx: &mut App| {
            if let Some(trigger) = &trigger {
                window.focus(trigger, cx);
            }
        };
        if event.keystroke.key == "escape" {
            if let Some(close) = &close {
                close(&false, window, cx);
            }
            refocus(window, cx);
            cx.stop_propagation();
            return;
        }
        match menu_key(&submenus, &event.keystroke, window, cx) {
            MenuKey::Ignored => return,
            MenuKey::Handled => {}
            MenuKey::Selected(closed) => {
                if closed {
                    refocus(window, cx);
                }
            }
            MenuKey::Step(direction) => match &step {
                Some(step) => step(direction, window, cx),
                None => return,
            },
        }
        window.refresh();
        cx.stop_propagation();
    }
}

/// How long an opening menu waits for a host to grow the frame before showing anyway.
const HOST_WAIT: Duration = Duration::from_millis(150);

/// As with the popover and hover card: a host that shows the view in a smaller frame, like the
/// docs previews, grows the frame to the page while an overlay is up. Placed before that, a menu
/// would flip away from the small frame's edge and then jump back, so an opening menu waits,
/// unplaced, until the window has grown (or briefly, in case it never does). Without a host
/// (a native app) it never waits.
#[derive(Default)]
pub(crate) struct HostWait {
    /// Whether the menu was mounted last frame.
    visible: bool,
    /// The window size and time when the menu last opened, while it waits.
    opened: Option<(Size<Pixels>, Duration)>,
}

impl HostWait {
    /// Whether the menu should stay unplaced this frame.
    pub(crate) fn waiting(&mut self, open: bool, window: &mut Window, cx: &App) -> bool {
        let hosted = cx.has_global::<OverlayHost>();
        let now = animation_clock(cx);
        let viewport = window.viewport_size();
        if !open {
            self.opened = None;
        } else if self.opened.is_none() && !self.visible {
            self.opened = Some((viewport, now));
        }
        let waiting = open
            && hosted
            && self.opened.is_some_and(|(size, at)| size == viewport && now.saturating_sub(at) < HOST_WAIT);
        if waiting {
            window.request_animation_frame();
        } else {
            self.opened = None;
        }
        waiting
    }

    /// Records whether the menu is mounted, after its presence updates.
    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }
}

/// Kept across frames: GPUI only knows where the trigger is after layout, so its bounds from
/// the last frame place the menu, and the focus handle has to outlive a frame for Escape.
struct DropdownState {
    trigger_bounds: Option<Bounds<Pixels>>,
    focus: FocusHandle,
    /// The trigger's own tab stop, so the keyboard can open the menu and get focus back.
    trigger_focus: FocusHandle,
    was_open: bool,
    presence: Presence,
    submenus: Rc<SubmenuTracker>,
    host: HostWait,
}

/// A menu that opens from a trigger. The parent view owns `open`.
#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    open: bool,
    trigger: Option<AnyElement>,
    entries: Vec<MenuEntry>,
    align: Align,
    width: Option<Pixels>,
    full_width: bool,
    side: Side,
    side_offset: Pixels,
    align_offset: Pixels,
    kind: MenuKind,
    on_open_change: Option<OpenChangeHandler>,
    on_step: Option<StepHandler>,
    trigger_radius: Option<Pixels>,
    style: MenuStyle,
    trigger_focus: Option<FocusHandle>,
    on_trigger_step: Option<StepHandler>,
}

impl DropdownMenu {
    pub fn new(id: impl Into<ElementId>, open: bool) -> Self {
        Self {
            id: id.into(),
            open,
            trigger: None,
            entries: Vec::new(),
            align: Align::Start,
            width: None,
            full_width: false,
            side: Side::Bottom,
            side_offset: px(4.0),
            align_offset: px(0.0),
            kind: MenuKind::Dropdown,
            on_open_change: None,
            on_step: None,
            trigger_radius: None,
            style: MenuStyle::default(),
            trigger_focus: None,
            on_trigger_step: None,
        }
    }

    /// The element that toggles the menu when clicked.
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// A non-interactive heading.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(MenuEntry::Label(label.into()));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// A row that opens a nested menu to the right on hover.
    pub fn submenu(mut self, submenu: Submenu) -> Self {
        self.entries.push(MenuEntry::Submenu(submenu));
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Which side of the trigger the menu opens on. Below it by default.
    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Stretches the trigger to the menu's full width, such as a switcher filling a sidebar row.
    pub fn full_width(mut self, full_width: bool) -> Self {
        self.full_width = full_width;
        self
    }

    /// A fixed width for the menu. By default it is as wide as the trigger, and at least 128px.
    /// Labels too long for it wrap.
    pub fn width(mut self, width: impl Into<gpui::Pixels>) -> Self {
        self.width = Some(width.into());
        self
    }

    /// Receives the *next* open value.
    pub fn on_open_change(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }

    /// Draws the rows as `kind` and places the panel `side_offset` away from the trigger and
    /// `align_offset` along it, for the menubar.
    pub(crate) fn styled(mut self, kind: MenuKind, side_offset: Pixels, align_offset: Pixels) -> Self {
        self.kind = kind;
        self.side_offset = side_offset;
        self.align_offset = align_offset;
        self
    }

    /// The trigger's corner radius, so its keyboard focus ring follows its shape. Defaults to a
    /// button's `rounded-lg`.
    pub fn trigger_radius(mut self, radius: impl Into<Pixels>) -> Self {
        self.trigger_radius = Some(radius.into());
        self
    }

    /// Draws the menu in another shadcn style, such as [`MenuStyle::NewYork`] for blocks built on
    /// new-york-v4. Nova by default.
    pub fn style(mut self, style: MenuStyle) -> Self {
        self.style = style;
        self
    }

    /// The trigger's focus handle and what Left or Right on the closed trigger do, for the
    /// menubar's roving focus.
    pub(crate) fn trigger_keys(mut self, focus: FocusHandle, step: StepHandler) -> Self {
        self.trigger_focus = Some(focus);
        self.on_trigger_step = Some(step);
        self
    }

    /// Left or Right past the menu's edge, for the menubar to open a neighbor.
    pub(crate) fn on_step(mut self, step: StepHandler) -> Self {
        self.on_step = Some(step);
        self
    }

    pub(crate) fn entries(mut self, entries: Vec<MenuEntry>) -> Self {
        self.entries.extend(entries);
        self
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = self.open;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| DropdownState {
            trigger_bounds: None,
            focus: cx.focus_handle(),
            trigger_focus: cx.focus_handle().tab_stop(true),
            was_open: false,
            presence: Presence::default(),
            submenus: Rc::default(),
            host: HostWait::default(),
        });
        let (trigger_bounds, focus, own_trigger_focus, just_opened, frame, submenus, marked) = state.update(cx, |state, cx| {
            let just_opened = open && !state.was_open;
            state.was_open = open;
            let waiting = state.host.waiting(open, window, cx);
            let frame = state.presence.update(open && !waiting, MENU_TRANSITION, window, cx);
            state.host.set_visible(frame.visible());
            // Counts as an overlay while waiting too, since that is what grows the frame.
            let marked = state.trigger_bounds.is_some() && (frame.visible() || waiting);
            (
                state.trigger_bounds,
                state.focus.clone(),
                state.trigger_focus.clone(),
                just_opened,
                frame,
                state.submenus.clone(),
                marked,
            )
        });
        if marked {
            mark_overlay(cx);
        }
        let trigger_focus = self.trigger_focus.unwrap_or(own_trigger_focus);
        submenus.track_menu_open(open);
        if just_opened {
            // Opened from the keyboard, Base UI highlights the first item.
            if window.last_input_was_keyboard() {
                submenus.highlight_first();
            }
            focus_when_mounted(focus.clone(), window);
        }

        let on_open_change = self.on_open_change;
        // Like a button's `focus-visible:ring-3 ring-ring/50 border-ring`, for keyboard focus only.
        // A menubar trigger is `outline-hidden` and shows no focus at all, as measured live.
        let ring = (self.kind != MenuKind::Menubar && focus_visible(&trigger_focus, window, cx)).then(|| {
            let theme = cx.theme();
            (theme.ring, self.trigger_radius.unwrap_or(theme.radius_lg()))
        });
        let trigger_step = self.on_trigger_step;
        let trigger = self.trigger.map(|trigger| {
            let handler = on_open_change.clone();
            let keys = on_open_change.clone();
            div()
                .id("dropdown-menu-trigger")
                .relative()
                .track_focus(&trigger_focus)
                .end_visible_focus_on_press(&trigger_focus, cx)
                .when_some(ring, |this, (color, radius)| {
                    this.rounded(radius).shadow(vec![BoxShadow {
                        color: color.opacity(0.5),
                        offset: point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: px(3.0),
                        inset: false,
                    }])
                })
                .when(self.full_width, |this| this.flex_1().min_w_0())
                .when_some(handler, |this, handler| {
                    this.on_click(move |_, window, cx| handler(&!open, window, cx))
                })
                // GPUI turns Enter and Space on the focused trigger into a click; Down opens the
                // menu too, as in Base UI, and in a menubar Left and Right move between triggers.
                // Esc closes an open menu even while focus is still on the trigger (a click
                // focuses it, and the panel only takes focus two frames after it opens).
                .when_some(keys.clone().filter(|_| open), |this, handler| {
                    this.on_key_down(move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            handler(&false, window, cx);
                            cx.stop_propagation();
                        }
                    })
                })
                .when_some(keys.filter(|_| !open), |this, handler| {
                    this.on_key_down(move |event, window, cx| match event.keystroke.key.as_str() {
                        "down" => {
                            handler(&true, window, cx);
                            cx.stop_propagation();
                        }
                        key @ ("left" | "right") => {
                            if let Some(step) = &trigger_step {
                                step(if key == "left" { -1 } else { 1 }, window, cx);
                                cx.stop_propagation();
                            }
                        }
                        _ => {}
                    })
                })
                .child(trigger)
                // The ring's `border-ring` drawn over the trigger's own border.
                .when_some(ring, |this, (color, radius)| {
                    this.child(div().absolute().inset_0().rounded(radius).border_1().border_color(color))
                })
        });

        let (side, align, kind) = (self.side, self.align, self.kind);
        let (side_offset, align_offset, width) = (self.side_offset, self.align_offset, self.width);
        let entries = self.entries;
        let step = self.on_step;
        let content = trigger_bounds.filter(|_| frame.visible()).map(|bounds| {
            let (anchor, corner, _) = placement(side, align);
            // `alignOffset` runs along the trigger, toward its far end for `End`.
            let along = if align == Align::End { -align_offset } else { align_offset };
            let offset = match side {
                Side::Bottom => point(along, side_offset),
                Side::Top => point(along, -side_offset),
                Side::Right => point(side_offset, along),
                Side::Left => point(-side_offset, along),
            };
            let close = on_open_change.clone();
            let keys = panel_keys(submenus.clone(), on_open_change.clone(), step.clone(), Some(trigger_focus.clone()));
            let guard = submenus.clone();
            let panel = menu_panel(self.style, kind, entries, on_open_change.clone(), submenus.clone(), cx)
                // Content animating out no longer blocks the page or answers to the pointer.
                .when(open, |this| this.occlude())
                .track_focus(&focus)
                // `w-(--anchor-width)` with the kind's minimum.
                .w(width.unwrap_or(bounds.size.width.max(kind.min_width())))
                .when(open, |this| {
                    this.on_mouse_down_out(move |event, window, cx| {
                        // Mousedown on the trigger is left to its click handler, or it would
                        // close here and reopen on mouseup. A submenu hangs outside the panel,
                        // so a press in it isn't outside the menu either.
                        if bounds.contains(&event.position) || guard.contains(event.position) {
                            return;
                        }
                        if let Some(close) = &close {
                            close(&false, window, cx);
                        }
                    })
                    .on_key_down(keys)
                });
            let panel = animate_overlay(panel, side, frame, SLIDE_IN);
            deferred(
                anchored()
                    .attach(bounds, corner)
                    .anchor(anchor)
                    .offset(offset)
                    .snap_to_window_with_margin(WINDOW_MARGIN)
                    .child(panel),
            )
            // Above dialogs (priority 2), so a menu inside a dialog is not drawn under it.
            .with_priority(3)
        });

        // The trigger keeps its own height even when a flex parent stretches this wrapper,
        // since the menu opens from the trigger's bounds.
        let full_width = self.full_width;
        div()
            .flex()
            .items_start()
            .when(full_width, |this| this.flex_1().min_w_0())
            .on_children_prepainted(move |bounds, _, cx| {
                state.update(cx, |state, cx| {
                    let first = bounds.first().copied();
                    if state.trigger_bounds != first {
                        state.trigger_bounds = first;
                        cx.notify();
                    }
                });
            })
            .id(self.id)
            .children(trigger)
            .children(content)
    }
}
