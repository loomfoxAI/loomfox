//! `loomfox worker skill` and `loomfox company skill`: give a bot (or the company's library) a
//! skill, or take one away, and record it in the channel the run was called in, where the app
//! shows a run's changes as one card.

use std::path::PathBuf;

use loomfox_core::channel::{self, COMPANY_LIBRARY, SkillChange};
use loomfox_core::skills::{self, Mode};
use loomfox_core::{Fox, Globe, Level, Scope};
use serde_json::json;

use crate::context::Here;
use crate::{Out, Result};

/// Where a change lands: a bot's folder, or the company's.
pub enum Target<'a> {
    Bot(&'a Fox),
    Company,
}

/// Adds (`add`) or removes the skills `names` at `target`, linked unless `copy`, and records the
/// change in `channel` (or the channel whose post woke the asking run). All or nothing: every
/// name is checked before anything changes.
pub fn change(here: &Here, target: Target, names: &[String], add: bool, copy: bool, channel: Option<String>) -> Result<Out> {
    let globe = Globe {
        account: here.globe.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default(),
        path: here.globe.clone(),
    };
    let (level, whose, to, has) = match &target {
        Target::Bot(fox) => (
            fox.path.clone(),
            fox.name.clone(),
            fox.id.clone(),
            Scope::new(&globe, Some(&here.company), Some(fox)).skills(),
        ),
        Target::Company => (
            here.company.path.clone(),
            "the company library".to_string(),
            COMPANY_LIBRARY.to_string(),
            Scope::new(&globe, Some(&here.company), None).skills(),
        ),
    };
    let own = |level_of: Level| matches!((&target, level_of), (Target::Bot(_), Level::Fox) | (Target::Company, Level::Company));
    let mut names: Vec<String> = names.iter().map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).collect();
    names.dedup();
    if names.is_empty() {
        return Err("Name at least one skill.".into());
    }
    let mut sources: Vec<PathBuf> = Vec::new();
    for name in &names {
        skills::validate_skill_name(name)?;
        let held = has.iter().find(|skill| &skill.name == name);
        if add {
            match held {
                Some(skill) if own(skill.level) => return Err(format!("{whose} already has {name}.").into()),
                Some(skill) if skill.level == Level::Company => {
                    return Err(format!("{whose} already has {name} from the company library.").into());
                },
                // The globe's skill, for the company to keep a link (or a copy) of its own.
                Some(skill) if matches!(target, Target::Company) => sources.push(skill.path.clone()),
                Some(_) => return Err(format!("{whose} already has {name} from the globe.").into()),
                None => sources.push(library_skill(name)?),
            }
        } else {
            match held {
                Some(skill) if own(skill.level) => {},
                Some(_) => {
                    return Err(format!("{whose}'s {name} comes from a wider level; remove it there, or turn it off on its Skills tab.").into());
                },
                None => return Err(format!("{whose} has no skill {name}.").into()),
            }
        }
    }
    let mode = if copy { Mode::Copy } else { Mode::Link };
    for (ix, name) in names.iter().enumerate() {
        if add {
            skills::add_skill(&level, &sources[ix], mode)?;
        } else {
            skills::remove_skill(&level, name)?;
        }
    }
    let session = crate::approval::agent_session();
    let posted_in = crate::approval::channel_or_runs(here, channel, session.as_ref())?;
    if let Some(name) = &posted_in
        && let Some(found) = channel::get(&here.company.path, name)
    {
        let by = session.as_ref().and_then(|session| session.fox.clone());
        let run = session.as_ref().and_then(|session| loomfox_core::dispatch::for_session(&here.company, &session.file)).map(|run| run.n);
        // A session with no bot is named by its run, or as unregistered: never as Loomfox,
        // which only the app speaks as. The channel shows who it was from trusted state.
        let (by, by_name) = match by {
            Some(id) => {
                let name = here.fox_name(&id);
                (id, name)
            },
            None => match run {
                Some(n) => (format!("dispatch:{n}"), String::new()),
                None => (loomfox_core::orchestrate::UNREGISTERED_HANDLE.to_string(), String::new()),
            },
        };
        let change = SkillChange {
            to: to.clone(),
            added: if add { names.clone() } else { Vec::new() },
            removed: if add { Vec::new() } else { names.clone() },
        };
        channel::skills_changed(&found, &by, &by_name, run, change)?;
    }
    let how = if !add {
        ""
    } else if copy {
        " (copied)"
    } else {
        " (linked)"
    };
    let verb = if add { "Gave" } else { "Took from" };
    let mut text = format!("{verb} {whose} {}{how}.", names.join(", "));
    if let Some(name) = &posted_in {
        text.push_str(&format!(" Recorded in #{name}."));
    }
    Ok(Out::new(
        text,
        json!({
            "to": to,
            "added": if add { names.clone() } else { Vec::new() },
            "removed": if add { Vec::new() } else { names.clone() },
            "mode": if add { Some(if copy { "copy" } else { "link" }) } else { None },
            "channel": posted_in,
        }),
    ))
}

/// The skill `name` in your skill library (`~/.agents/skills/{name}`, where `npx skills add -g`
/// puts them).
fn library_skill(name: &str) -> Result<PathBuf> {
    let home = skills::home().ok_or("No home folder to find your skill library in.")?;
    let dir = skills::store(&home).join("skills");
    for path in [dir.join(name), dir.join(format!("{name}.md"))] {
        if path.exists() {
            return Ok(path);
        }
    }
    Err(format!("No skill {name} in the company, the globe or your skill library ({}).", dir.display()).into())
}

/// A bot's own skills (in its folder), each with where it comes from: `linked` (follows the
/// original) or `copied`.
pub fn own_skills(fox: &Fox) -> Vec<(String, &'static str)> {
    skills::level_skills(&fox.path).into_iter().map(|skill| (skill.name, if skill.link.is_some() { "linked" } else { "copied" })).collect()
}
