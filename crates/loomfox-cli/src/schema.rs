//! `loomfox agent-context`: every command and option as JSON, read from the command tree itself
//! so it can't fall behind.

use clap::{Arg, ArgAction, Command, CommandFactory};
use serde_json::{Value, json};

use crate::Out;
use crate::cli::Cli;

fn arg_json(arg: &Arg) -> Value {
    let flag = matches!(arg.get_action(), ArgAction::SetTrue | ArgAction::SetFalse | ArgAction::Count);
    let values: Vec<String> = arg.get_possible_values().iter().map(|value| value.get_name().to_string()).collect();
    json!({
        "name": arg.get_id().as_str(),
        "long": arg.get_long().map(|long| format!("--{long}")),
        "positional": arg.is_positional(),
        "required": arg.is_required_set(),
        "flag": flag,
        "multiple": matches!(arg.get_action(), ArgAction::Append) || arg.get_num_args().is_some_and(|n| n.max_values() > 1),
        "values": values,
        "default": arg.get_default_values().iter().map(|value| value.to_string_lossy().to_string()).collect::<Vec<_>>(),
        "help": arg.get_help().map(|help| help.to_string()),
    })
}

/// Every runnable command (the leaves), as `loomfox a b`.
fn commands(command: &Command, path: &mut Vec<String>, out: &mut Vec<Value>) {
    for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set() && sub.get_name() != "help") {
        path.push(sub.get_name().to_string());
        if sub.has_subcommands() {
            commands(sub, path, out);
        } else {
            let args: Vec<Value> = sub
                .get_arguments()
                .filter(|arg| !arg.is_global_set() && !["help", "version"].contains(&arg.get_id().as_str()))
                .map(arg_json)
                .collect();
            out.push(json!({
                "command": format!("loomfox {}", path.join(" ")),
                "about": sub.get_about().map(|about| about.to_string()),
                "args": args,
            }));
        }
        path.pop();
    }
}

pub fn schema() -> Value {
    let root = Cli::command();
    let mut list = Vec::new();
    commands(&root, &mut Vec::new(), &mut list);
    let global: Vec<Value> = root.get_arguments().filter(|arg| arg.is_global_set()).map(arg_json).collect();
    json!({
        "name": "loomfox",
        "version": env!("CARGO_PKG_VERSION"),
        "about": root.get_about().map(|about| about.to_string()),
        "global_options": global,
        "commands": list,
        "environment": {
            "LOOMFOX_ROOT": "The Loomfox folder (default ~/loomfox).",
            "LOOMFOX_GLOBE": "Work only in this globe: its folder under globes/ or its name. Unset, commands see every globe's companies.",
            "LOOMFOX_HOST_DIR": "The session host's folder (default ~/Library/Application Support/Loomfox).",
            "LOOMFOX_AGENT_PATH": "Folders searched for agent commands before the login shell's PATH (for tests).",
            "LOOMFOX_TRASH_DIR": "Where `project remove --trash` moves folders (default ~/.Trash; for tests).",
            "LOOMFOX_STATE_DIR": "Where the app's own state is kept, including trusted-repos.toml from `project trust` (default ~/Library/Application Support/Loomfox). Debug builds only: a release build always uses the folder in your home as the system gives it.",
            "LOOMFOX_SESSION": "Set in every Loomfox session: its session file, for the agent's hooks. Who runs a command is never read from it: the session host tells it from the process itself. Deciding approvals, trusting a project, changing reporting lines or budgets and giving folder access are done in the Loomfox app, never from the command line; `worker create` files a hire approval.",
            "LOOMFOX_FOX": "The bot a session runs as, for the agent to read. Who runs a command is never read from it.",
            "LOOMFOX_COMPANY": "The session's company; used when --company isn't given, so commands in a session work with several companies.",
            "LOOMFOX_DISPATCH": "Set in a session started on a task: its dispatch number (handle `dispatch:<n>`); `ask` and `done` need it.",
            "LOOMFOX_TASK": "The task a dispatched session works on.",
            "LOOMFOX_PROJECT": "The project of the task a dispatched session works on.",
            "LOOMFOX_MEMORY": "A dispatched session's own copy of its bot's MEMORY.md, merged back at `done`.",
        },
        "output": "Text by default; --json prints one JSON document. Errors: exit code 1 with a message on stderr (and {\"error\": …} on stdout with --json); `agent wait` exits 2 on timeout.",
        "concepts": {
            "company": "A folder of projects and bots; --company picks one (id or name), else the only or last-used one.",
            "project": "Code (a git repository worked on in tasks) or a plain folder; named by its id.",
            "task": "Work on a project, named by its number. In a code project a started task has its own folder and branch task/{n}-{slug}; merging brings it into its base.",
            "worker": "A bot profile (name, role, portrait, skills, memory); named by its id, which never changes. On disk it is a folder in foxes/ with a fox.toml; `loomfox fox …` still works as an alias of `loomfox worker …`, and JSON output has `fox` keys next to the `worker` ones for one version.",
            "session": "A program running in the session host, named by its number; the app shows it as a tab in its task.",
            "approval": "A decision only the user makes (publish, hire, budget, decision), named by its number. Bots file them with `approval request` and must not decide them; publishing waits for approval unless the bot's permissions allow publishing without asking.",
            "budget": "A bot's monthly budget in API-equivalent US dollars ([budget] monthly_usd in fox.toml); at its hard stop the app pauses the bot's sessions and launching it is refused until the user raises it.",
            "reports_to": "Who a bot reports to: the user (stored as the id \"GOD\") or another bot. A bot with no manager, a missing one or a circular line can't take tasks.",
        },
    })
}

/// The CLI's schema, and (when a company is chosen or there is only one) its workers: see
/// [`crate::data::workers_json`].
pub fn agent_context(global: &crate::context::Global) -> Out {
    let mut value = schema();
    if let Ok(here) = crate::context::company(global) {
        value["workers"] = Value::Array(crate::data::workers_json(&here));
    }
    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
    Out::new(text, value)
}
