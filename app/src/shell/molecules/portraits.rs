//! Fox portraits: fifteen sample foxes to pick from (the brand's own hand-inked foxes, bundled), or
//! an uploaded PNG, JPEG or WebP of up to 5 MB. Used by the New fox dialog and by the Edit
//! profile dialog (name, role, portrait), opened from a fox's avatar or name in the sidebar and
//! from its avatar in the header.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, Focusable, Image, ImageFormat, ImageSource, ObjectFit, PathPromptOptions, Window, div,
    img, prelude::*, px,
};
use loomfox_core::fox::{self, Portrait};

use crate::shell::Shell;
use crate::shell::pages::hire_onboard::{TINTS, tint_thumb, tint_warm, tinted, warm_tint};
use crate::tokens::brand;
use crate::data;
use crate::tokens::icons::{ARROW_UP_FROM_LINE, ROTATE_CW, icon};
use crate::tokens::theme::Theme;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::dialog::Dialog;
use crate::ui::input::TextInput;
use crate::ui::label::Label;
use crate::ui::tooltip::Tooltip;

/// The sample portraits, all PNG.
pub(in crate::shell) use loomfox_core::portraits::SAMPLES;

thread_local! {
    static SAMPLE_IMAGES: RefCell<Vec<Arc<Image>>> = const { RefCell::new(Vec::new()) };
}

pub(in crate::shell) fn sample_image(ix: usize) -> Arc<Image> {
    SAMPLE_IMAGES.with(|images| {
        let mut images = images.borrow_mut();
        if images.is_empty() {
            images.extend(SAMPLES.iter().map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))));
        }
        images[ix].clone()
    })
}

fn format_of(ext: &str) -> ImageFormat {
    match ext {
        "jpg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        _ => ImageFormat::Png,
    }
}

#[derive(Clone)]
pub(in crate::shell) enum Choice {
    /// The fox's portrait as it is (Edit profile): its file, or none.
    Current {
        name: String,
        portrait: Option<PathBuf>,
    },
    Sample(usize),
    Upload {
        portrait: Portrait,
        image: Arc<Image>,
    },
}

/// The portrait being picked, and why the last upload was refused.
pub(in crate::shell) struct Picker {
    pub choice: Choice,
    /// The paper a picked sample is drawn on, an index into [`TINTS`]: 0 is the art as drawn.
    pub tint: usize,
    /// Samples other foxes in the company already wear.
    pub taken: Vec<usize>,
    pub error: Option<String>,
}

impl Picker {
    /// A random sample, preferring one no other fox in the company wears.
    pub fn new(company: Option<&data::CompanyView>, except: Option<&str>) -> Self {
        let taken = company.map(|company| worn_samples(company, except)).unwrap_or_default();
        let mut picker = Self { choice: Choice::Sample(0), tint: 0, taken, error: None };
        picker.shuffle();
        picker
    }

    /// The fox's current portrait, kept unless another is picked. One that is a sample as drawn
    /// shows as that sample picked, so its tints can be tried on it.
    pub fn current(company: Option<&data::CompanyView>, fox: &str) -> Self {
        let taken = company.map(|company| worn_samples(company, Some(fox))).unwrap_or_default();
        let portrait = company.and_then(|company| company.profile(fox)).and_then(|profile| profile.portrait.clone());
        let sample = portrait.as_ref().and_then(|path| std::fs::read(path).ok()).and_then(|bytes| SAMPLES.iter().position(|sample| *sample == bytes.as_slice()));
        let name = company.map(|company| company.fox_name(fox)).unwrap_or_else(|| fox.to_string());
        let choice = match sample {
            Some(ix) => Choice::Sample(ix),
            None => Choice::Current { name, portrait },
        };
        Self { choice, tint: 0, taken, error: None }
    }

    /// Another random sample (not the current one), preferring unworn ones.
    pub fn shuffle(&mut self) {
        let current = match self.choice {
            Choice::Sample(ix) => Some(ix),
            Choice::Upload { .. } | Choice::Current { .. } => None,
        };
        let free: Vec<usize> =
            (0..SAMPLES.len()).filter(|ix| !self.taken.contains(ix) && Some(*ix) != current).collect();
        let pool: Vec<usize> =
            if free.is_empty() { (0..SAMPLES.len()).filter(|ix| Some(*ix) != current).collect() } else { free };
        self.choice = Choice::Sample(pool[random() % pool.len()]);
        self.error = None;
    }

    /// The picked portrait; None when the current one is kept.
    pub fn portrait(&self) -> Option<Portrait> {
        match &self.choice {
            Choice::Current { .. } => None,
            Choice::Sample(ix) => Some(Portrait { ext: "png".into(), bytes: tinted(*ix, self.tint).1 }),
            Choice::Upload { portrait, .. } => Some(portrait.clone()),
        }
    }

    pub(in crate::shell) fn preview(&self, size: f32) -> AnyElement {
        let image = |source: ImageSource| {
            img(source).size_full().rounded(px(18.0)).object_fit(ObjectFit::Cover).into_any_element()
        };
        match &self.choice {
            Choice::Current { portrait: Some(path), .. } => image(path.clone().into()),
            Choice::Current { name, portrait: None } => crate::shell::molecules::foxes::fox_avatar(name, None, size),
            Choice::Sample(ix) => image(tinted(*ix, self.tint).0.into()),
            Choice::Upload { image: upload, .. } => image(upload.clone().into()),
        }
    }
}

/// Which sample each fox in the company (but `except`) wears, by comparing its portrait file with
/// the samples.
fn worn_samples(company: &data::CompanyView, except: Option<&str>) -> Vec<usize> {
    company
        .profiles
        .iter()
        .filter(|profile| Some(profile.id.as_str()) != except)
        .filter_map(|profile| profile.portrait.as_ref())
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|bytes| SAMPLES.iter().position(|sample| *sample == bytes.as_slice()))
        .collect()
}

fn random() -> usize {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher
        .write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    hasher.finish() as usize
}

/// The picker a listener works on: the New fox form's or the Choose portrait dialog's.
pub(in crate::shell) type PickerOf = fn(&mut Shell) -> &mut Picker;

/// The Edit profile dialog for an existing fox: its name, role and portrait.
pub(in crate::shell) struct ProfileForm {
    pub open: bool,
    /// The id of the fox being edited.
    pub fox: String,
    pub name: Entity<TextInput>,
    pub role: Entity<TextInput>,
    pub picker: Picker,
    pub busy: bool,
    pub error: Option<String>,
}

impl ProfileForm {
    pub fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            open: false,
            fox: String::new(),
            name: cx.new(|cx| TextInput::new(cx).placeholder("Any name, e.g. Bram")),
            role: cx.new(|cx| TextInput::new(cx).placeholder("What it does, e.g. writer, QA, designer")),
            picker: Picker::new(None, None),
            busy: false,
            error: None,
        }
    }
}

impl Shell {
    /// "Upload…": a file prompt, then the chosen image is checked off the UI thread.
    pub(in crate::shell) fn upload_portrait(&mut self, picker_of: PickerOf, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as portrait".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.portrait_from_file(path, picker_of, window, cx));
        })
        .detach();
    }

    /// Reads `path` as the picked portrait off the UI thread (Choose file…, or a file dropped
    /// on the picker), or says why it can't be one.
    pub(in crate::shell) fn portrait_from_file(&mut self, path: PathBuf, picker_of: PickerOf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { load_upload(path) }).await;
            let _ = this.update(cx, |this, cx| {
                let picker = picker_of(this);
                match result {
                    Ok(portrait) => {
                        let image = Arc::new(Image::from_bytes(format_of(&portrait.ext), portrait.bytes.clone()));
                        picker.choice = Choice::Upload { portrait, image };
                        picker.error = None;
                    },
                    Err(error) => picker.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The portrait row: a large preview, the samples, Upload… and Shuffle.
    pub(in crate::shell) fn portrait_picker(
        &self,
        picker: &Picker,
        picker_of: PickerOf,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = match picker.choice {
            Choice::Sample(ix) => Some(ix),
            Choice::Upload { .. } | Choice::Current { .. } => None,
        };
        let thumbs = (0..SAMPLES.len()).map(|ix| {
            let on = selected == Some(ix);
            div()
                .id(("portrait-sample", ix))
                .flex_none()
                .size(px(32.0))
                .rounded(px(8.0))
                .overflow_hidden()
                .cursor_pointer()
                .border_2()
                .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                .hover(|style| style.opacity(0.85))
                .child(img(tint_thumb(ix, picker.tint)).size_full().rounded(px(6.0)).object_fit(ObjectFit::Cover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let picker = picker_of(this);
                    picker.choice = Choice::Sample(ix);
                    picker.error = None;
                    cx.notify();
                }))
        });
        div()
            .flex()
            .gap_3()
            .items_center()
            .child(
                div()
                    .flex_none()
                    .size(px(88.0))
                    .rounded(px(18.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.border)
                    .child(picker.preview(88.0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .on_children_prepainted(|bounds, _, _| {
                                crate::probe::record_all("portrait-sample-", &bounds)
                            })
                            .children(thumbs),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .on_children_prepainted(|bounds, _, _| {
                                crate::probe::record_all("portrait-action-", &bounds)
                            })
                            .child(
                                Button::new("portrait-upload", "Upload…")
                                    .variant(ButtonVariant::Outline)
                                    .size(ButtonSize::Sm)
                                    .leading(icon(ARROW_UP_FROM_LINE).size(px(14.0)).text_color(theme.foreground))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.upload_portrait(picker_of, window, cx)
                                    })),
                            )
                            .child(
                                Tooltip::new("portrait-shuffle-tip", "Another sample portrait").trigger(
                                    Button::new("portrait-shuffle", "")
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::Sm)
                                        .icon_only()
                                        .leading(icon(ROTATE_CW).size(px(14.0)).text_color(theme.foreground))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            picker_of(this).shuffle();
                                            cx.notify();
                                        })),
                                ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("PNG, JPEG or WebP, up to 5 MB"),
                            ),
                    )
                    .children(self.tint_swatches("portrait-tint", picker, picker_of, |_, _| {}, cx))
                    .when_some(picker.error.clone(), |this, error| {
                        this.child(div().text_xs().text_color(theme.destructive).child(error))
                    }),
            )
            .into_any_element()
    }

    /// Makes every sample on `tint` off the UI thread (the thumbnails show the art as drawn
    /// until then), and draws again when they are ready.
    pub(in crate::shell) fn warm_tints(&mut self, tint: usize, cx: &mut Context<Self>) {
        if tint_warm(tint) {
            return;
        }
        let task = cx.background_executor().spawn(async move { warm_tint(tint) });
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// The tints a picked sample can be drawn on, as hiring offers them; none unless a sample
    /// is picked (an upload or the portrait kept stays as it is). `then` runs after a pick.
    pub(in crate::shell) fn tint_swatches(
        &self,
        key: &'static str,
        picker: &Picker,
        picker_of: PickerOf,
        then: fn(&mut Shell, &mut Context<Shell>),
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(picker.choice, Choice::Sample(_)) {
            return None;
        }
        let swatches = TINTS.iter().enumerate().map(|(ix, (name, hex))| {
            let on = picker.tint == ix;
            crate::shell::pages::onboarding::probed(
                format!("{key}-{ix}"),
                Tooltip::new(gpui::SharedString::from(format!("{key}-tip-{ix}")), *name).trigger(
                    div()
                        .id(gpui::SharedString::from(format!("{key}-{ix}")))
                        .size(px(22.0))
                        .rounded_full()
                        .border_2()
                        .border_color(if on { brand::fox_orange() } else { gpui::transparent_black() })
                        .p(px(2.0))
                        .cursor_pointer()
                        .hover(|style| style.opacity(0.85))
                        .child(div().size_full().rounded_full().bg(gpui::rgb(*hex)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let picker = picker_of(this);
                            picker.tint = ix;
                            picker.error = None;
                            this.warm_tints(ix, cx);
                            then(this, cx);
                            cx.notify();
                        })),
                ),
            )
        });
        Some(div().flex().flex_wrap().gap_1().children(swatches).into_any_element())
    }

    /// Opens Edit profile for fox `fox` (its id), filled with its name, role and portrait.
    pub(in crate::shell) fn open_profile(&mut self, fox: String, window: &mut Window, cx: &mut Context<Self>) {
        let role =
            self.current_company().and_then(|c| c.profile(&fox)).and_then(|p| p.role.clone()).unwrap_or_default();
        let name = self.current_company().map(|c| c.fox_name(&fox)).unwrap_or_else(|| fox.clone());
        let picker = Picker::current(self.current_company(), &fox);
        let form = &mut self.profile;
        form.name.update(cx, |input, cx| input.set_text(name, window, cx));
        form.role.update(cx, |input, cx| input.set_text(role, window, cx));
        form.picker = picker;
        form.fox = fox;
        form.busy = false;
        form.error = None;
        form.open = true;
        cx.notify();
    }

    /// Saves the display name, role and portrait. The fox keeps its id, so its folder, branch
    /// and running sessions are untouched, and every view shows the new name once reloaded.
    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(company) = self.current_company() else { return };
        let form = &self.profile;
        let id = form.fox.clone();
        let others: Vec<String> =
            company.profiles.iter().filter(|profile| profile.id != id).map(|profile| profile.name.clone()).collect();
        let name = match fox::validate_display_name(&form.name.read(cx).text(), &others) {
            Ok(name) => name,
            Err(error) => {
                self.profile.error = Some(error);
                cx.notify();
                return;
            },
        };
        let name_changed = name != company.fox_name(&id);
        let role = form.role.read(cx).text().trim().to_string();
        let role_changed = role != company.profile(&id).and_then(|p| p.role.clone()).unwrap_or_default();
        let portrait = form.picker.portrait();
        let company_path = company.path.clone();
        let root = self.root.clone();
        self.profile.busy = true;
        self.profile.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let written = match &portrait {
                Some(portrait) => Some(fox::set_portrait(&company_path, &id, portrait)?),
                None => None,
            };
            if role_changed {
                fox::set_role(&company_path, &id, &role)?;
            }
            if name_changed {
                fox::set_name(&company_path, &id, &name)?;
            }
            let companies = data::load(root);
            let git = data::statuses(&companies);
            Ok::<_, String>((written, companies, git))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.profile.busy = false;
                match result {
                    Ok((written, companies, git)) => {
                        // The same file name may now hold another image.
                        if let Some(path) = written {
                            ImageSource::from(path).remove_asset(cx);
                        }
                        this.profile.open = false;
                        this.apply(companies, git, cx);
                    },
                    Err(error) => this.profile.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Edit profile dialog. It has no trigger of its own: the sidebar rows and the header
    /// open it with [`Shell::open_profile`].
    pub(in crate::shell) fn profile_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.profile;
        let field = |label: &'static str, input: AnyElement| {
            div().flex().flex_col().gap_2().child(Label::new(label)).child(input)
        };
        let id = form.fox.clone();
        let body = if form.open {
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(field("Name", form.name.clone().into_any_element())))
                        .child(div().flex_1().min_w_0().child(field("Role", form.role.clone().into_any_element()))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Only the display name changes; the bot's folder, branch and sessions stay the same.")
                        .child(div().font_family(crate::tokens::fonts::SANS).font_features(crate::tokens::fonts::numeric()).child(format!("id: {id}"))),
                )
                .child(field(
                    "Portrait",
                    self.portrait_picker(&form.picker, |this| &mut this.profile.picker, theme, cx),
                ))
                .when_some(form.error.clone(), |this, error| {
                    this.child(
                        div()
                            .p_2()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.destructive)
                            .text_xs()
                            .text_color(theme.destructive)
                            .child(error),
                    )
                })
                .into_any_element()
        } else {
            div().into_any_element()
        };
        let footer = div()
            .flex()
            .gap_2()
            .on_children_prepainted(|bounds, _, _| crate::probe::record_all("pf-footer-", &bounds))
            .child(Button::new("pf-cancel", "Cancel").variant(ButtonVariant::Outline).on_click(cx.listener(
                |this, _, _, cx| {
                    this.profile.open = false;
                    cx.notify();
                },
            )))
            .child(
                Button::new("pf-save", if form.busy { "Saving…" } else { "Save" })
                    .disabled(form.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.save_profile(window, cx))),
            );
        Dialog::new("fox-profile", form.open)
            .width(px(520.0))
            .initial_focus(form.name.read(cx).focus_handle(cx))
            .title("Edit profile")
            .description(format!(
                "{}'s name, role and portrait.",
                self.current_company().map(|c| c.fox_name(&form.fox)).unwrap_or_else(|| form.fox.clone())
            ))
            .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                if !*open {
                    this.profile.open = false;
                    cx.notify();
                }
            }))
            .child(body)
            .footer(footer)
            .into_any_element()
    }
}

fn load_upload(path: PathBuf) -> Result<Portrait, String> {
    let portrait = Portrait::from_file(&path)?;
    // Refuse files that only start like an image.
    image::load_from_memory(&portrait.bytes).map_err(|_| "That file isn't an image Loomfox can read.".to_string())?;
    Ok(portrait)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_must_be_real_images_under_5_mb() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("fox.png");
        std::fs::write(&good, SAMPLES[0]).unwrap();
        assert_eq!(load_upload(good).unwrap().ext, "png");
        let text = dir.path().join("notes.png");
        std::fs::write(&text, "just text").unwrap();
        assert!(load_upload(text).is_err());
        let fake = dir.path().join("fake.png");
        std::fs::write(&fake, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        assert!(load_upload(fake).is_err());
        let big = dir.path().join("big.png");
        let mut bytes = SAMPLES[0].to_vec();
        bytes.resize(fox::MAX_PORTRAIT_BYTES + 1, 0);
        std::fs::write(&big, bytes).unwrap();
        assert!(load_upload(big).unwrap_err().contains("5 MB"));
    }

    #[test]
    fn shuffle_prefers_unworn_samples() {
        let mut picker = Picker { choice: Choice::Sample(0), tint: 3, taken: (1..SAMPLES.len() - 1).collect(), error: None };
        for _ in 0..20 {
            picker.shuffle();
            let Choice::Sample(ix) = picker.choice else { panic!() };
            assert!(ix == 0 || ix == SAMPLES.len() - 1);
        }
        assert_eq!(picker.tint, 3, "Generate keeps the tint");
    }

    /// A sample picked after hire (Identity, Edit profile) saves on its tint, as hiring does;
    /// on Paper it is the sample as drawn, and a kept or uploaded portrait ignores the tint.
    #[test]
    fn a_sample_picked_after_hire_saves_on_its_tint() {
        let mut picker = Picker { choice: Choice::Sample(3), tint: 5, taken: Vec::new(), error: None };
        let saved = picker.portrait().unwrap();
        assert_eq!(saved.ext, "png");
        assert_eq!(saved.bytes, tinted(3, 5).1);
        assert_ne!(saved.bytes, SAMPLES[3], "the tint is baked in");
        picker.tint = 0;
        assert_eq!(picker.portrait().unwrap().bytes, SAMPLES[3]);
        picker.tint = 5;
        picker.choice = Choice::Current { name: "Wren".into(), portrait: None };
        assert!(picker.portrait().is_none());
        assert_eq!(Picker::new(None, None).tint, 0, "a new picker starts on Paper");
    }
}
