//! `loomfox bridge`: what your phone is served from this Mac ([`loomfox_bridge`]). For now it
//! reads what waits on you across all your companies and prints it each time it changes; the
//! phone's encrypted link comes on top of the same service.

use serde_json::json;

use crate::context::{self, Global};
use crate::{Out, Result};

pub fn bridge(global: &Global, once: bool, every: u64) -> Result<Out> {
    // A bot's agent must never be the one serving your phone: it could answer its own requests.
    crate::approval::refuse_agents("Only you can run the bridge for your phone, not a bot's agent.")?;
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
