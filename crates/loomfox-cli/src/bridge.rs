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
    needs
        .iter()
        .map(|need| match need {
            NeedView::Command { company_name, n, bot, call, .. } => format!("{company_name} #{n}: {bot} asks to run {}", call.lines().next().unwrap_or_default()),
            NeedView::Folder { company_name, n, title, .. } => format!("{company_name} #{n}: {title}"),
            NeedView::Message { company_name, from, subject, .. } => format!("{company_name}: {from}: {subject}"),
            NeedView::OnMac { company_name, n, title, .. } => format!("{company_name} #{n}: {title}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
