//! A bot's turn, after hyuskui's AI Elements: [`model`] works out what a turn shows from its run's
//! records, [`trace`] draws the pieces, [`task_chat`] puts a task's thread together, [`task_sessions`] lists its sessions and opens one, [`dm`] a direct message conversation, [`channel`] a bot's answer in a channel, [`changes`] what its edits changed.

pub(in crate::shell) mod changes;
pub(in crate::shell) mod channel;
pub(in crate::shell) mod dm;
pub(in crate::shell) mod model;
pub(in crate::shell) mod task_chat;
pub(in crate::shell) mod task_sessions;
pub(in crate::shell) mod trace;
