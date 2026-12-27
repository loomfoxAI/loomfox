//! Runs a command inside the fence, for trying things by hand:
//! `fence_run <home> <root> <state> <open> <git_dir> <notes> <socket> -- <program> <args…>`.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let split = args.iter().position(|arg| arg == "--").expect("-- before the command");
    let [home, root, state, open, git_dir, notes, socket] = <[String; 7]>::try_from(args[..split].to_vec()).expect("seven paths");
    let plan = loomfox_fence::Plan {
        home: home.into(),
        root: root.into(),
        state: state.clone().into(),
        host: state.into(),
        open: vec![open.into()],
        git_dirs: vec![git_dir.into()],
        read_only: vec![],
        bot_folder: Some(notes.into()),
        sockets: vec![socket.into()],
        tmp: std::env::var_os("TMPDIR").map(Into::into),
    };
    let (program, wrapped) = plan.wrap(&args[split + 1], &args[split + 2..]);
    let status = std::process::Command::new(program).args(wrapped).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}
