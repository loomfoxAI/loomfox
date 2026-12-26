//! `loomfox bridge`: what your phone is served from this Mac ([`loomfox_bridge`]): what waits
//! on you across all your companies, printed each time it changes. It never listens for a
//! phone: only the app does (Settings › Phones), so an agent running as you can't start a
//! remote control of its own from here.

use serde_json::json;

use crate::context::{self, Global};
use crate::{Out, Result};

pub fn bridge(global: &Global, once: bool, every: u64) -> Result<Out> {
    // A bot's agent must never be the one serving your phone: it could answer its own requests.
    // Started by Loomfox's helper or by you, outside every session: never from a session, where a
    // bot's agent could run it.
    if crate::approval::in_a_session() {
        return Err(crate::Fail { message: "Only you can run the bridge for your phone, not a bot's agent.".into(), code: 3 });
    }
    let root = context::root()?;
    if once {
        let needs = loomfox_bridge::Service::new(&root, loomfox_bridge::NoEnv).needs();
        let text = lines(&needs);
        return Ok(Out::new(text, json!({ "needs": needs })));
    }
    loomfox_core::platform::catch_stop();
    let json = global.json;
    loomfox_bridge::watch(&root, std::time::Duration::from_secs(every), loomfox_core::platform::stop_requested, |needs| {
        if json {
            println!("{}", json!({ "needs": needs }));
        } else {
            println!("{}", lines(needs));
        }
    });
    Ok(Out::new("", json!({ "stopped": true })))
}

/// One line per thing waiting on you, or that nothing is.
fn lines(needs: &[loomfox_bridge::NeedView]) -> String {
    use loomfox_bridge::NeedView;
    if needs.is_empty() {
        return "Nothing waits on you.".into();
    }
    // Every field can come from a bot: escaped onto one line, so none can draw on the terminal
    // (move the cursor, recolour, fake a prompt) or start a line of its own.
    let one = |text: &str| loomfox_core::visible::escaped(text).replace('\n', "\\u{a}");
    needs
        .iter()
        .map(|need| match need {
            NeedView::Command { company_name, n, bot, call, .. } => {
                format!("{} #{n}: {} asks to run {}", one(company_name), one(bot), loomfox_core::approval::command::first_line(call))
            },
            NeedView::Folder { company_name, n, title, .. } => format!("{} #{n}: {}", one(company_name), one(title)),
            NeedView::Message { company_name, from, subject, .. } => format!("{}: {}: {}", one(company_name), one(from), one(subject)),
            NeedView::OnMac { company_name, n, title, .. } => format!("{} #{n}: {}", one(company_name), one(title)),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use loomfox_bridge::NeedView;

    const NASTY: &str = "x\u{1b}[2J\u{1b}[31mFAKE\nAllow? [y]\u{9b}1A\u{7}";

    fn clean(line: &str) {
        assert!(!line.chars().any(|c| c.is_control()), "{line:?}");
        assert!(!line.contains('\u{1b}') && !line.contains('\n'), "{line:?}");
    }

    #[test]
    fn nothing_a_bot_wrote_reaches_the_terminal_raw() {
        let needs = vec![
            NeedView::Command {
                company: "me/co".into(),
                company_name: NASTY.into(),
                n: 1,
                bot: NASTY.into(),
                agent: NASTY.into(),
                title: NASTY.into(),
                call: NASTY.into(),
                tool: NASTY.into(),
                place: NASTY.into(),
                cwd: NASTY.into(),
                cwd_usual: true,
                extra: NASTY.into(),
                hash: String::new(),
                needs_review: false,
                asked: String::new(),
                expires: String::new(),
                bot_id: String::new(),
                why: NASTY.into(),
                task: None,
                steps: Vec::new(),
            },
            NeedView::Folder { company: "me/co".into(), company_name: NASTY.into(), n: 2, bots: Vec::new(), agent: NASTY.into(), title: NASTY.into(), place: NASTY.into(), folder: NASTY.into(), why: NASTY.into(), asked: String::new(), bot_ids: Vec::new(), project: NASTY.into(), task: None },
            NeedView::Message { company: "me/co".into(), company_name: NASTY.into(), id: "m".into(), from: NASTY.into(), kind: "question".into(), subject: NASTY.into(), body: NASTY.into(), task: None, at: String::new(), from_id: String::new(), agent: NASTY.into(), choices: vec![NASTY.into()], channel: None, thread: None },
            NeedView::OnMac { company: "me/co".into(), company_name: NASTY.into(), n: 3, what: "budget".into(), title: NASTY.into(), from: NASTY.into(), asked: String::new(), from_id: String::new() },
        ];
        let text = super::lines(&needs);
        assert_eq!(text.lines().count(), 4, "{text}");
        for line in text.lines() {
            clean(line);
            assert!(line.contains("\\u{1b}"), "{line}");
        }
        // The command shows its first line only, marked as cut.
        assert!(text.lines().next().unwrap().ends_with('…'));
    }
}
