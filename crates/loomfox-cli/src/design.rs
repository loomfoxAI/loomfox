//! `loomfox design …`: designs in the company folder, through `loomfox_core::design`. Bots
//! draw versions here, and answer in a comment's thread through the session host, which writes
//! the reply as the session's own bot; comments, resolving them and picking a version are the
//! app's, so this only reads them.

use std::path::Path;

use loomfox_core::design::{self, Author, Design, Page, Source, Target, Version, VersionState, render, transfer};
use loomfox_core::fox;
use serde_json::{Value, json};

use crate::cli::{DesignCommand, DesignCommentCommand, DesignPageCommand, DesignStateArg};
use crate::context::{self, Global, Here};
use crate::{Out, Result};

/// The most a version's HTML file may weigh.
const HTML_MAX: u64 = 5 * 1024 * 1024;

pub fn design(global: &Global, command: DesignCommand) -> Result<Out> {
    let here = context::company(global)?;
    let company = here.company.path.clone();
    match command {
        DesignCommand::List => {
            let designs = design::list(&company);
            let mut text = String::new();
            let mut items = Vec::new();
            for found in &designs {
                let status = found.status(&company);
                let pages = found.pages.len();
                text.push_str(&format!(
                    "{:<24} {} · {} · {} · {pages} {}\n",
                    found.id,
                    found.name,
                    found.project,
                    status.label(),
                    if pages == 1 { "page" } else { "pages" }
                ));
                items.push(design_json(&here, found, false));
            }
            if designs.is_empty() {
                text = "No designs yet. Start one with `loomfox design create --name NAME --project PROJECT`.".into();
            }
            Ok(Out::new(text, Value::Array(items)))
        },
        DesignCommand::Show { design: id } => {
            let found = open(&company, &id)?;
            design::records::try_read(&company, &found)?;
            Ok(Out::new(show_text(&here, &found), design_json(&here, &found, true)))
        },
        DesignCommand::Create { name, project, page, from, post } => {
            here.project(&project)?;
            let created_from = match from {
                Some(from) => Some(source(&from, post)?),
                None => None,
            };
            let made = design::create(&company, design::NewDesign { name, project, created_from, first_page: page })?;
            let text = format!(
                "Made {} ({}) for {} with page {}.\nDraw a version: loomfox design draw {}\n",
                made.name,
                made.id,
                made.project,
                made.pages.first().map(|page| page.name.as_str()).unwrap_or_default(),
                made.id
            );
            Ok(Out::new(text, design_json(&here, &made, false)))
        },
        DesignCommand::Rename { design: id, name } => {
            let renamed = design::rename(&company, &id, &name)?;
            Ok(Out::new(format!("Renamed {id} to {}.", renamed.name), design_json(&here, &renamed, false)))
        },
        DesignCommand::Page { command: DesignPageCommand::Add { design: id, name } } => {
            let page = design::add_page(&company, &id, &name)?;
            Ok(Out::new(format!("Added page {} ({}) to {id}.", page.name, page.id), page_json(&here, &page)))
        },
        DesignCommand::Draw { design: id, page, title } => {
            let page = page_of(&company, &id, page)?;
            let version = design::start_version(&company, &id, &page.id, title, author())?;
            let text = format!(
                "Drawing version {} of {}. Save it with:\n  loomfox design save {id} --page {} --version {} --file FILE\n",
                version.label, page.name, page.id, version.id
            );
            Ok(Out::new(text, version_json(&here, &version)))
        },
        DesignCommand::Save { design: id, page, file, version, original, assets, title } => {
            let page = page_of(&company, &id, page)?;
            let html = read_html(&file)?;
            let assets = assets.or_else(|| file.parent().map(|dir| dir.join("assets")).filter(|dir| dir.is_dir()));
            let target = match version {
                _ if original => Target::Original,
                Some(version) if version == "original" => Target::Original,
                Some(version) => Target::Existing(version.to_ascii_lowercase()),
                None => Target::Next,
            };
            let draft = design::Draft { target, html: &html, assets: assets.as_deref(), title, author: author() };
            let saved = design::save_version(&company, &id, &page.id, draft)?;
            let layers = design::layers(&saved.version).len();
            let mut text = format!(
                "Saved version {} of {} ({layers} layers) as {}\nTo change it, edit that file and save it again with --version {}.\n",
                saved.version.label,
                page.name,
                saved.version.html_path().display(),
                saved.version.id
            );
            if !saved.lost_layers.is_empty() {
                text.push_str(&format!("Layers no longer there (comments on them lose their place): {}.\n", saved.lost_layers.join(", ")));
            }
            if !saved.removed.is_empty() {
                text.push_str(&format!("Removed: {}.\n", saved.removed.join(", ")));
            }
            if !saved.assets.is_empty() {
                text.push_str(&format!("Assets copied: {}.\n", saved.assets.len()));
            }
            for skipped in &saved.skipped {
                text.push_str(&format!("Not copied: {skipped}.\n"));
            }
            let mut value = version_json(&here, &saved.version);
            value["layers"] = json!(layers);
            value["removed"] = json!(saved.removed);
            value["assets"] = json!(saved.assets);
            value["skipped"] = json!(saved.skipped);
            value["lost_layers"] = json!(saved.lost_layers);
            Ok(Out::new(text, value))
        },
        DesignCommand::Export { design: id, page, version, out, force, format, scale } => {
            if !force && std::fs::symlink_metadata(&out).is_ok() {
                return Err(format!("{} is already there; add --force to replace it.", out.display()).into());
            }
            let scale = render::Scale::new(scale).ok_or("--scale is 1, 2 or 3.")?;
            let found = open(&company, &id)?;
            match version {
                Some(version) => {
                    let format = export_format(format.as_deref(), &out, false)?;
                    let page = page_of(&company, &id, page)?;
                    let wanted = version.to_ascii_lowercase();
                    let shown = page.version(&wanted).ok_or_else(|| format!("No version {version} on page {}.", page.id))?;
                    if !format.drawn() {
                        let exported = transfer::export_version_to(shown, &out)?;
                        let mut text = format!("Exported version {} of {} to {}\n", shown.label, page.name, out.display());
                        for file in &exported.missing {
                            text.push_str(&format!("Not put in (gone, a link, or not an image or a font): {file}\n"));
                        }
                        return Ok(Out::new(text, json!({ "out": out, "format": format.ext(), "missing": exported.missing })));
                    }
                    if shown.state != VersionState::Ready {
                        return Err(format!("Version {} isn't ready yet, so there is nothing to draw.", shown.label).into());
                    }
                    let drawn = render::render_blocking(shown, format, scale)?;
                    loomfox_core::write_atomic(&out, &drawn.bytes).map_err(|error| format!("Couldn't write {}: {error}", out.display()))?;
                    let size = if format.scaled() { format!(" at {}", scale.label()) } else { String::new() };
                    let mut text = format!("Exported version {} of {} as {}{size} to {}\n", shown.label, page.name, format.label(), out.display());
                    for file in &drawn.missing {
                        text.push_str(&format!("Not put in (gone, a link, or not an image or a font): {file}\n"));
                    }
                    Ok(Out::new(text, json!({ "out": out, "format": format.ext(), "scale": format.scaled().then_some(scale.get()), "bytes": drawn.bytes.len(), "missing": drawn.missing })))
                },
                None => {
                    let format = export_format(format.as_deref(), &out, true)?;
                    let only: Option<Vec<(String, String)>> = match page {
                        Some(page) => {
                            let page = found.page(&page).ok_or_else(|| format!("No page {page} in {id}. Its pages: {}.", page_ids(&found)))?;
                            Some(page.versions.iter().map(|version| (page.id.clone(), version.id.clone())).collect())
                        },
                        None => None,
                    };
                    let count = |files: usize| if files == 1 { "1 version".to_string() } else { format!("{files} versions") };
                    if format.drawn() {
                        let transfer::ExportedDesign { zip, files, missing } = render::render_design_blocking(&found, only.as_deref(), format, scale)?;
                        loomfox_core::write_atomic(&out, &zip).map_err(|error| format!("Couldn't write {}: {error}", out.display()))?;
                        let mut text = format!("Exported {} as {} to {}\n", count(files.len()), format.label(), out.display());
                        for file in &missing {
                            text.push_str(&format!("Not put in (gone, a link, or not an image or a font): {file}\n"));
                        }
                        return Ok(Out::new(text, json!({ "out": out, "format": format.ext(), "files": files, "missing": missing })));
                    }
                    let exported = transfer::export_design_to(&found, only.as_deref(), &out)?;
                    let mut text = format!("Exported {} to {}\n", count(exported.files.len()), out.display());
                    for file in &exported.missing {
                        text.push_str(&format!("Not put in (gone, a link, or not an image or a font): {file}\n"));
                    }
                    Ok(Out::new(text, json!({ "out": out, "format": format.ext(), "files": exported.files, "missing": exported.missing })))
                },
            }
        },
        DesignCommand::Import { design: id, page, file } => {
            let page = page_of(&company, &id, page)?;
            let saved = transfer::import_file(&company, &id, &page.id, &file)?;
            let layers = design::layers(&saved.version).len();
            let mut text = format!("Imported {} as version {} of {} ({layers} layers)\n", file.display(), saved.version.label, page.name);
            if !saved.removed.is_empty() {
                text.push_str(&format!("Removed: {}.\n", saved.removed.join(", ")));
            }
            for skipped in &saved.skipped {
                text.push_str(&format!("Not copied: {skipped}.\n"));
            }
            let missing = transfer::missing_assets(&saved.version);
            if !missing.is_empty() {
                text.push_str(&format!("Not in the version, so shown broken: {}. Save it again with --version {} and --assets DIR to bring them.\n", missing.join(", "), saved.version.id));
            }
            let mut value = version_json(&here, &saved.version);
            value["layers"] = json!(layers);
            value["removed"] = json!(saved.removed);
            value["assets"] = json!(saved.assets);
            value["skipped"] = json!(saved.skipped);
            value["missing"] = json!(missing);
            Ok(Out::new(text, value))
        },
        DesignCommand::Mark { design: id, page, version, state, note } => {
            let page = page_of(&company, &id, page)?;
            let state = match state {
                DesignStateArg::Drawing => VersionState::Drawing,
                DesignStateArg::Failed => VersionState::Failed,
            };
            let version = design::set_state(&company, &id, &page.id, &version.to_ascii_lowercase(), state, note)?;
            Ok(Out::new(format!("Version {} of {} is {}.", version.label, page.name, state.as_str()), version_json(&here, &version)))
        },
        DesignCommand::Layers { design: id, page, version } => {
            let page = page_of(&company, &id, page)?;
            let version = version.to_ascii_lowercase();
            let found = page.version(&version).ok_or_else(|| format!("No version {version} on page {}.", page.id))?;
            let layers = design::layers(found);
            let mut text = String::new();
            for layer in &layers {
                let depth = depth(&layers, layer);
                text.push_str(&format!("{}{} <{}>{}\n", "  ".repeat(depth), layer.id, layer.tag, if layer.text.is_empty() { String::new() } else { format!(" {}", layer.text) }));
            }
            if layers.is_empty() {
                text = format!("Version {} has no layers yet.", found.label);
            }
            Ok(Out::new(text, json!(layers)))
        },
        DesignCommand::Comment { command: DesignCommentCommand::Reply { design: id, comment, text } } => {
            let found = open(&company, &id)?;
            let records = design::records::try_read(&company, &found)?;
            if !records.comments.iter().any(|each| each.id == comment) {
                return Err(format!("No comment {comment} on {id}. See them with `loomfox design show {id}`.").into());
            }
            // The records are Loomfox's: the session host writes the reply, as this session's bot.
            let dir = loomfox_host::dir().ok_or("No session host to keep the reply.")?;
            let body = json!({ "company": company, "design": id, "comment": comment, "text": text });
            loomfox_host::client::keep_item(&dir, "design-reply", &body).map_err(|why| format!("The reply wasn't kept: {why}"))?;
            let thread = design::records::read(&company, &found).comments.into_iter().find(|each| each.id == comment);
            let reply = thread.as_ref().and_then(|each| each.replies.last());
            let text = format!("Replied in comment {comment}'s thread on {}.", found.name);
            Ok(Out::new(text, json!({ "design": id, "comment": comment, "reply": reply.map(|reply| &reply.id) })))
        },
    }
}

/// How many layers `layer` is in.
fn depth(layers: &[design::Layer], layer: &design::Layer) -> usize {
    let mut depth = 0;
    let mut parent = layer.parent.as_deref();
    while let Some(id) = parent
        && depth < 64
    {
        depth += 1;
        parent = layers.iter().find(|other| other.id == id).and_then(|other| other.parent.as_deref());
    }
    depth
}

fn open(company: &Path, id: &str) -> Result<Design> {
    design::open(company, id).ok_or_else(|| format!("No design {id}. See `loomfox design list`.").into())
}

/// The page `page` names, or the design's only one.
fn page_of(company: &Path, id: &str, page: Option<String>) -> Result<Page> {
    let found = open(company, id)?;
    match page {
        Some(page) => found.page(&page).cloned().ok_or_else(|| format!("No page {page} in {id}. Its pages: {}.", page_ids(&found)).into()),
        None if found.pages.len() == 1 => Ok(found.pages[0].clone()),
        None => Err(format!("{id} has several pages; name one with --page: {}.", page_ids(&found)).into()),
    }
}

fn page_ids(found: &Design) -> String {
    found.pages.iter().map(|page| page.id.as_str()).collect::<Vec<_>>().join(", ")
}

fn read_html(file: &Path) -> Result<String> {
    let meta = std::fs::metadata(file).map_err(|error| format!("Can't read {}: {error}", file.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", file.display()).into());
    }
    if meta.len() > HTML_MAX {
        return Err("A version's HTML file may be at most 5 MB; put images in its assets folder.".into());
    }
    std::fs::read_to_string(file).map_err(|error| format!("Can't read {} as text: {error}", file.display()).into())
}

/// `channel:ID`, `dm:BOT` or `task:N`.
fn source(from: &str, post: Option<String>) -> Result<Source> {
    let (kind, id) = from.split_once(':').unwrap_or_default();
    if !matches!(kind, "channel" | "dm" | "task") || id.trim().is_empty() {
        return Err(format!("--from is channel:ID, dm:BOT or task:N, not {from:?}.").into());
    }
    Ok(Source { kind: kind.into(), id: id.trim().into(), post })
}

/// Who this command draws as: the session's bot, you outside every session, else no one known.
fn author() -> Author {
    match crate::approval::author() {
        author if author == fox::GOD => Author::Person(author),
        author if author == loomfox_core::orchestrate::UNREGISTERED_HANDLE => Author::Unknown,
        author => Author::Bot(author),
    }
}

/// Who wrote a comment or a reply, from Loomfox's own records: there, you are "You".
fn author_name(here: &Here, author: &Author) -> String {
    match author {
        Author::Bot(id) => here.fox_name(id),
        Author::Person(id) if id == fox::GOD => "You".into(),
        Author::Person(id) => id.clone(),
        Author::Imported => "Imported".into(),
        Author::Unknown => "Unknown".into(),
    }
}

/// Who a version says drew it: whatever wrote its `version.toml` said so, so it is never "You"
/// and always marked unverified.
fn drawn_by(here: &Here, author: &Author) -> String {
    match author {
        Author::Bot(id) => format!("{} (unverified)", here.fox_name(id)),
        Author::Person(id) if id == fox::GOD => "Terminal (unverified)".into(),
        Author::Person(id) => format!("{id} (unverified)"),
        Author::Imported => "Imported (unverified)".into(),
        Author::Unknown => "Unknown".into(),
    }
}

fn author_json(here: &Here, author: &Author) -> Value {
    author_value(author, author_name(here, author), true)
}

/// A version's author, as [`drawn_by`] says it.
fn drawn_json(here: &Here, author: &Author) -> Value {
    author_value(author, drawn_by(here, author), false)
}

fn author_value(author: &Author, name: String, verified: bool) -> Value {
    let (kind, id) = match author {
        Author::Bot(id) => ("bot", Some(id.as_str())),
        Author::Person(id) => ("person", Some(id.as_str())),
        Author::Imported => ("imported", None),
        Author::Unknown => ("unknown", None),
    };
    json!({ "kind": kind, "id": id, "name": name, "verified": verified })
}

fn version_json(here: &Here, version: &Version) -> Value {
    json!({
        "id": version.id,
        "label": version.label,
        "title": version.title,
        "author": drawn_json(here, &version.author),
        "state": version.state.as_str(),
        "created": version.created,
        "note": version.note,
        "file": version.html_path(),
        "assets": version.assets_dir(),
    })
}

fn page_json(here: &Here, page: &Page) -> Value {
    json!({
        "id": page.id,
        "name": page.name,
        "order": page.order,
        "versions": page.versions.iter().map(|version| version_json(here, version)).collect::<Vec<_>>(),
    })
}

fn design_json(here: &Here, found: &Design, comments: bool) -> Value {
    let records = design::records::read(&here.company.path, found);
    let mut value = json!({
        "id": found.id,
        "name": found.name,
        "project": found.project,
        "status": records.status(&here.company.path, found).as_str(),
        "created": found.created,
        "created_from": found.created_from,
        "pages": found.pages.iter().map(|page| {
            let mut value = page_json(here, page);
            value["picked"] = json!(records.picked_for(&page.id).map(|choice| &choice.version));
            value["picked_changed"] = json!(records.picked_for(&page.id).is_some() && records.current_pick(found, &page.id).is_none());
            value
        }).collect::<Vec<_>>(),
    });
    if comments {
        value["comments"] = records
            .open_comments()
            .map(|comment| {
                json!({
                    "id": comment.id,
                    "page": comment.page,
                    "version": comment.version,
                    "anchor": comment.anchor,
                    "author": author_json(here, &comment.author),
                    "text": comment.text,
                    "created": comment.created,
                    "replies": comment.replies.iter().map(|reply| json!({
                        "id": reply.id,
                        "author": author_json(here, &reply.author),
                        "text": reply.text,
                        "created": reply.created,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
    }
    value
}

/// A version's label (A, Original) from its folder name.
fn label(version: &str) -> String {
    design::version_label(version).unwrap_or_else(|| version.to_string())
}

/// Someone's words in a thread: control characters out, and every line after the first marked
/// "| " under `indent`, so no line of it can pass for another author's.
fn said(text: &str, indent: &str) -> String {
    design::plain_text(text).lines().collect::<Vec<_>>().join(&format!("\n{indent}| "))
}

fn show_text(here: &Here, found: &Design) -> String {
    let records = design::records::read(&here.company.path, found);
    let mut text = format!("{} ({}) · {} · {}\n", found.name, found.id, found.project, records.status(&here.company.path, found).label());
    if let Some(from) = &found.created_from {
        let place = match from.kind.as_str() {
            "channel" => format!("#{}", from.id),
            "dm" => format!("a direct message with {}", here.fox_name(&from.id)),
            _ => format!("task {}", from.id),
        };
        text.push_str(&format!("Asked in {place}\n"));
    }
    text.push_str("\nPages\n");
    for page in &found.pages {
        let picked = match (records.picked_for(&page.id), records.current_pick(found, &page.id)) {
            (Some(pick), Some(_)) => format!(" · using {}", label(&pick.version)),
            (Some(pick), None) => format!(" · {} was picked, and has changed since", label(&pick.version)),
            (None, _) => String::new(),
        };
        text.push_str(&format!("  {:<20} {}{picked}\n", page.id, page.name));
        if page.versions.is_empty() {
            text.push_str("    no versions yet\n");
        }
        for version in &page.versions {
            let title = version.title.as_deref().map(|title| format!(" · {title}")).unwrap_or_default();
            let note = version.note.as_deref().map(|note| format!(" · {note}")).unwrap_or_default();
            text.push_str(&format!("    {:<9} {:<8} {}{title}{note}\n", version.label, version.state.as_str(), drawn_by(here, &version.author)));
            if loomfox_core::is_regular_file(&version.html_path()) {
                text.push_str(&format!("              {}\n", version.html_path().display()));
            }
        }
    }
    let open: Vec<_> = records.open_comments().collect();
    if !open.is_empty() {
        text.push_str("\nOpen comments\n");
        for comment in open {
            let on = match &comment.anchor {
                Some(design::records::Anchor::Layer { layer }) => format!(" on {layer}"),
                _ => String::new(),
            };
            let version = if comment.version.is_empty() { "whole page".to_string() } else { label(&comment.version) };
            text.push_str(&format!(
                "  {:<4} {} · {version}{on}  {}: {}\n",
                comment.id,
                found.page(&comment.page).map_or(comment.page.as_str(), |page| page.name.as_str()),
                author_name(here, &comment.author),
                said(&comment.text, "         ")
            ));
            for reply in &comment.replies {
                text.push_str(&format!("         {}: {}\n", author_name(here, &reply.author), said(&reply.text, "         ")));
            }
        }
    }
    text
}

/// The format `design export` writes: --format, else what --out's extension names, else HTML.
/// A zip (`zipped`) holds files of that format, so --out ends in .zip; a single file's --out
/// may not name another format than --format.
fn export_format(asked: Option<&str>, out: &Path, zipped: bool) -> Result<render::Format> {
    let asked = match asked {
        Some(text) => Some(render::Format::parse(text).ok_or_else(|| format!("--format is html, png, jpg, svg or pdf, not {text}."))?),
        None => None,
    };
    let ext = out.extension().and_then(|ext| ext.to_str()).map(|ext| ext.to_ascii_lowercase());
    if zipped {
        if ext.as_deref() != Some("zip") {
            return Err("Without --version, --out is a .zip of every version.".into());
        }
        return Ok(asked.unwrap_or(render::Format::Html));
    }
    let named = render::Format::of_path(out);
    match (asked, named) {
        (Some(asked), Some(named)) if asked != named => Err(format!("--out ends in .{}, but --format is {}.", ext.unwrap_or_default(), asked.ext()).into()),
        (Some(asked), _) => Ok(asked),
        (None, Some(named)) => Ok(named),
        (None, None) => Ok(render::Format::Html),
    }
}
