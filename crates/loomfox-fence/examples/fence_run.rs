//! Runs a command inside the fence, for trying things by hand:
//! `fence_run <home> <root> <state> <open> <git_dir> <notes> <socket> -- <program> <args…>`.
//! The command gets a fresh temp folder of its own as `TMPDIR`, removed when it ends.
//! `FENCE_CLAUDE_JSON=1` leaves `~/.claude.json` writable; `FENCE_OPEN` (`:`-separated) opens
//! more folders.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let split = args.iter().position(|arg| arg == "--").expect("-- before the command");
    let [home, root, state, open, git_dir, notes, socket] = <[String; 7]>::try_from(args[..split].to_vec()).expect("seven paths");
    let tmp = loomfox_fence::session_tmp(&std::env::temp_dir()).expect("a temp folder");
    let plan = loomfox_fence::Plan {
        home: home.into(),
        root: root.into(),
        state: state.clone().into(),
        host: state.into(),
        open: std::iter::once(open.into()).chain(std::env::var("FENCE_OPEN").unwrap_or_default().split(':').filter(|dir| !dir.is_empty()).map(Into::into)).collect(),
        git_dirs: vec![git_dir.into()],
        read_only: vec![],
        bot_folder: Some(notes.into()),
        sockets: vec![socket.into()],
        tmp: Some(tmp.clone()),
        claude_json_writable: std::env::var_os("FENCE_CLAUDE_JSON").is_some_and(|value| value == "1"),
    };
    let bin = loomfox_fence::session_tools(&tmp).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    eprintln!("fence_run: agent note: {}", loomfox_fence::AGENT_NOTE);
    let (program, wrapped) = plan.wrap(&args[split + 1], &args[split + 2..]).unwrap_or_else(|why| panic!("{why}"));
    let status = std::process::Command::new(program).args(wrapped).env("PATH", &path).env("TMPDIR", &tmp).env("CLAUDE_CODE_TMPDIR", &tmp).env("TMPPREFIX", tmp.join("zsh")).env("PYTHONPYCACHEPREFIX", tmp.join("pycache")).status().unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
    std::process::exit(status.code().unwrap_or(1));
}
