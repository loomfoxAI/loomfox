//! `loomfox bridge`: what your phone is served from this Mac ([`loomfox_bridge`]). It prints
//! what waits on you across all your companies each time it changes, or with `--listen` serves
//! the phones already paired with this Mac. Phones are paired only in the app (Settings ›
//! Phones): no command here shows a pairing code, so an agent that got past the check below
//! still couldn't pair a phone of its own.

use serde_json::json;

use crate::context::{self, Global};
use crate::{Out, Result};

pub fn bridge(global: &Global, once: bool, every: u64, listen: bool) -> Result<Out> {
    // A bot's agent must never be the one serving your phone: it could answer its own requests.
    crate::approval::refuse_agents("Only you can run the bridge for your phone, not a bot's agent.")?;
    let root = context::root()?;
    if once {
        let needs = loomfox_bridge::Service::new(&root, loomfox_bridge::NoEnv).needs();
        let text = lines(&needs);
        return Ok(Out::new(text, json!({ "needs": needs })));
    }
    loomfox_core::platform::catch_stop();
    if listen {
        return serve(&root);
    }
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

/// Serves the paired phones until stopped, or until none is left.
fn serve(root: &std::path::Path) -> Result<Out> {
    use loomfox_bridge::{listen, proto, store};
    let dir = store::dir().ok_or("Loomfox's state folder can't be found.")?;
    let phones = store::Phones::in_dir(&dir);
    if phones.list()?.is_empty() {
        return Err("No phone is paired with this Mac. Pair one in the Loomfox app: Settings › Phones.".into());
    }
    let config = listen::Config { root: root.to_path_buf(), dir, addrs: listen::addresses(), port: proto::PORT, pairing: false, follow_network: true };
    let listener = listen::Listener::start(config, loomfox_host::actions::HostEnv::new())?;
    let at = listener.bound().iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    eprintln!("Serving your paired phones at {at}. Ctrl-C stops.");
    while !loomfox_core::platform::stop_requested() {
        std::thread::sleep(std::time::Duration::from_millis(500));
        // The last phone signed out (in the app): nothing left to serve.
        if phones.list().is_ok_and(|list| list.is_empty()) {
            break;
        }
    }
    drop(listener);
    Ok(Out::new("Stopped serving your phones.", json!({ "stopped": true })))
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
                asked: String::new(),
                expires: String::new(),
            },
            NeedView::Folder { company: "me/co".into(), company_name: NASTY.into(), n: 2, bots: Vec::new(), agent: NASTY.into(), title: NASTY.into(), place: NASTY.into(), folder: NASTY.into(), why: NASTY.into(), asked: String::new() },
            NeedView::Message { company: "me/co".into(), company_name: NASTY.into(), id: "m".into(), from: NASTY.into(), kind: "question".into(), subject: NASTY.into(), body: NASTY.into(), task: None, at: String::new() },
            NeedView::OnMac { company: "me/co".into(), company_name: NASTY.into(), n: 3, what: "budget".into(), title: NASTY.into(), from: NASTY.into(), asked: String::new() },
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
