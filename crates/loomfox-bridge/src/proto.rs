//! The phone link's wire format, version 1: the types live in `loomfox-link`, which the phone
//! apps share, so both ends read one definition. See docs/BRIDGE.md.

use serde::Serialize;
use serde_json::Value;

use loomfox_host::actions::Env;

pub use loomfox_link::proto::*;

use crate::Service;

/// Answers `request` with `service`: the one place a phone's request turns into an action.
pub fn answer<E: Env>(service: &Service<E>, request: Request) -> Result<Value, String> {
    fn json(value: impl Serialize) -> Result<Value, String> {
        serde_json::to_value(value).map_err(|error| error.to_string())
    }
    match request {
        Request::Companies {} => json(service.companies()),
        Request::Needs {} => json(service.needs()),
        Request::AllowCommand { company, n, hash } => json(service.allow_command(&company, n, &hash)?),
        Request::DeclineCommand { company, n } => json(service.decline_command(&company, n)?),
        Request::FolderNotNow { company, n } => json(service.folder_not_now(&company, n)?),
        Request::Reply { company, mail, text } => json(service.reply(&company, &mail, &text)?),
        Request::Channels { company } => json(service.channels(&company)?),
        Request::Posts { company, channel, limit } => json(service.posts(&company, &channel, limit)?),
        Request::Post { company, channel, text, thread } => json(service.post(&company, &channel, &text, thread.as_deref())?),
        Request::Bots { company } => json(service.bots(&company)?),
        Request::Dm { company, bot, limit } => json(service.dm(&company, &bot, limit)?),
        Request::DmSend { company, bot, text } => json(service.dm_send(&company, &bot, &text)?),
        Request::Tasks { company } => json(service.tasks(&company)?),
    }
}

