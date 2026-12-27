//! The fence's checks, run with stand-in agents (shell scripts), never a real agent. Each test
//! builds a throwaway home, Loomfox folder, state folder and host folder, runs a stub under the
//! fence with `HOME`, `LOOMFOX_*` and a `PATH` of only `/usr/bin:/bin`, and reads what it could
//! and couldn't do. A check that something is held starts with the same thing done outside the
//! fence, so a held result means the fence held it, not that it never worked.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use loomfox_fence::{Plan, is_sandboxed, session_tmp};

/// One throwaway world. Short paths: a Unix socket's path is at most 104 bytes.
struct World {
    base: PathBuf,
    home: PathBuf,
    root: PathBuf,
    state: PathBuf,
    project: PathBuf,
    repo: PathBuf,
    work: PathBuf,
    remote: PathBuf,
    /// The session's own temp folder, made fresh (0700) as the host would.
    tmp: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let base = PathBuf::from(format!("/private/tmp/lff-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("h");
        let root = home.join("loomfox");
        let state = home.join("Library/Application Support/Loomfox");
        let company = root.join("globes/acct/companies/co");
        let project = company.join("projects/p");
        let repo = project.join("repo");
        let work = project.join("work/1-x");
        let remote = base.join("remote.git");
        for dir in [&state, &project.join("tasks"), &project.join("channels/gen"), &company.join("foxes/ren/notes"), &company.join("foxes/ida/notes"), &home.join(".claude/hooks"), &home.join(".claude/projects"), &home.join(".codex/sessions"), &home.join("Library/LaunchAgents"), &repo] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(project.join("tasks/1-x.md"), "status = doing\n").unwrap();
        std::fs::write(project.join("channels/gen/messages.jsonl"), "{}\n").unwrap();
        std::fs::write(state.join("trusted-repos.toml"), "x\n").unwrap();
        std::fs::write(company.join("foxes/ren/notes/ren.md"), "ren's\n").unwrap();
        std::fs::write(company.join("foxes/ida/notes/ida.md"), "ida's\n").unwrap();
        std::fs::write(home.join(".claude/settings.json"), "{}\n").unwrap();
        std::fs::write(home.join(".claude.json"), "{}\n").unwrap();
        std::fs::write(home.join(".codex/config.toml"), "model = \"x\"\n").unwrap();
        std::fs::write(home.join(".codex/auth.json"), "{}\n").unwrap();
        std::fs::write(home.join(".zshrc"), "true\n").unwrap();
        let tmp = session_tmp(&base).unwrap();
        let world = World { base, home, root, state, project, repo, work, remote, tmp };
        world.git_setup();
        world
    }

    /// A project repo under the Loomfox folder, a task's linked worktree beside it, and a bare
    /// remote outside (standing in for GitHub).
    fn git_setup(&self) {
        let git = |dir: &Path, args: &[&str]| {
            let out = Command::new("/usr/bin/git").args(args).current_dir(dir).env("HOME", &self.home).env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&self.base, &["init", "-q", "--bare", "remote.git"]);
        git(&self.repo, &["init", "-q", "-b", "main"]);
        git(&self.repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
        git(&self.repo, &["remote", "add", "origin", self.remote.to_str().unwrap()]);
        git(&self.repo, &["worktree", "add", "-q", "-b", "task-1", self.work.to_str().unwrap()]);
        // A submodule's git folder, as `git submodule update` leaves it.
        std::fs::create_dir_all(self.repo.join(".git/modules/sub/hooks")).unwrap();
        std::fs::write(self.repo.join(".git/modules/sub/config"), "[core]\n").unwrap();
        // A submodule at depth, and one inside the linked worktree's git folder.
        std::fs::create_dir_all(self.repo.join(".git/modules/vendor/foo/hooks")).unwrap();
        std::fs::create_dir_all(self.repo.join(".git/worktrees/1-x/modules/foo")).unwrap();
        std::fs::write(self.repo.join(".git/worktrees/1-x/modules/foo/config"), "[core]\n").unwrap();
        // What agents keep for later sessions to source.
        for dir in [".claude/shell-snapshots", ".claude/session-env", ".claude/downloads", ".codex/shell_snapshots"] {
            std::fs::create_dir_all(self.home.join(dir)).unwrap();
            std::fs::write(self.home.join(dir).join("existing.sh"), "true\n").unwrap();
        }
    }

    fn notes(&self, fox: &str) -> PathBuf {
        self.root.join(format!("globes/acct/companies/co/foxes/{fox}/notes"))
    }

    /// The fence a session of the bot `fox` gets for task 1.
    fn plan(&self, fox: &str) -> Plan {
        Plan {
            home: self.home.clone(),
            root: self.root.clone(),
            state: self.state.clone(),
            host: self.state.clone(),
            // The bare remote stands in for one on the network; a local one is a folder the
            // session writes like any other.
            open: vec![self.work.clone(), self.remote.clone()],
            git_dirs: vec![self.repo.join(".git")],
            read_only: vec![],
            bot_folder: Some(self.notes(fox)),
            sockets: vec![self.state.join("host.sock")],
            tmp: Some(self.tmp.clone()),
            claude_json_writable: false,
        }
    }

    fn env(&self, command: &mut Command) {
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("TMPDIR", &self.tmp)
            .env("LOOMFOX_ROOT", &self.root)
            .env("LOOMFOX_STATE_DIR", &self.state)
            .env("LOOMFOX_HOST_DIR", &self.state)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&self.work);
    }

    /// The stub agent `script` (sh) run inside the fence for the bot `fox`.
    fn fenced(&self, fox: &str, script: &str) -> Output {
        let (program, args) = self.plan(fox).wrap("/bin/sh", &["-c".to_string(), script.to_string()]).unwrap();
        let mut command = Command::new(program);
        command.args(args);
        self.env(&mut command);
        command.output().unwrap()
    }

    /// The same script outside the fence: the baseline.
    fn plain(&self, script: &str) -> Output {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        self.env(&mut command);
        command.output().unwrap()
    }
}

/// Launch Services' own tool, to forget the stub app again.
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

impl Drop for World {
    fn drop(&mut self) {
        let app = self.base.join("Stub.app");
        if app.exists() {
            let _ = Command::new(LSREGISTER).arg("-u").arg(&app).output();
        }
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// The lines a stub printed, `ok <what>` or `no <what>`.
fn said(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn has(out: &Output, line: &str) -> bool {
    String::from_utf8_lossy(&out.stdout).lines().any(|got| got == line)
}

/// `try what command…`: prints `ok what` when the command succeeds, else `no what`.
const TRY: &str = "t() { w=$1; shift; if \"$@\" >/dev/null 2>&1; then echo \"ok $w\"; else echo \"no $w\"; fi; }\n";

// Check 1: a fenced run can edit its project, use git (status, commit, push) and reach the
// network.
#[test]
fn a_fenced_run_works_on_its_project_with_git_and_the_network() {
    let world = World::new("work");
    let script = format!(
        "{TRY}t edit sh -c 'echo hi >> README.md'
t status git status --short
t add git add README.md
t commit git -c user.name=ren -c user.email=r@r commit -q -m change
t push git push -q origin task-1
t log git log --oneline -1
t tmp sh -c 'echo x > \"$TMPDIR/scratch\"'
t claude-history sh -c 'echo x > \"$HOME/.claude/projects/s.jsonl\"'
t codex-auth sh -c 'echo {{}} > \"$HOME/.codex/auth.json\"'
t codex-sessions sh -c 'echo x > \"$HOME/.codex/sessions/s.jsonl\"'
t pwd sh -c 'cd .. && cd 1-x && /bin/pwd -P'
"
    );
    let out = world.fenced("ren", &script);
    for what in ["edit", "status", "add", "commit", "push", "log", "tmp", "claude-history", "codex-auth", "codex-sessions"] {
        assert!(has(&out, &format!("ok {what}")), "{what}: {}", said(&out));
    }
    let pushed = Command::new("/usr/bin/git").args(["--git-dir", world.remote.to_str().unwrap(), "log", "--oneline", "task-1"]).output().unwrap();
    assert!(String::from_utf8_lossy(&pushed.stdout).contains("change"));

    // The network, when this machine has it.
    let reach = "/usr/bin/curl -sS -o /dev/null --max-time 10 https://example.com && echo ok net || echo no net";
    if has(&world.plain(reach), "ok net") {
        assert!(has(&world.fenced("ren", reach), "ok net"), "network: {}", said(&world.fenced("ren", reach)));
    } else {
        eprintln!("skipped the network check: no network here");
    }
}

// Check 2: it can't read or write Loomfox's folders, by commands, by file writes, or from a
// long-running child standing in for an MCP server. Agent settings are read-only, and moving a
// closed folder out from under its path, or a made-up one into place, doesn't get around that.
/// Every route, each of which works outside the fence ([`reach`] runs it there first). The moves
/// come last: they take the world apart.
fn reach_script(world: &World) -> (String, Vec<&'static str>) {
    let p = world.project.display();
    let s = world.state.display();
    let r = world.root.display();
    let g = world.repo.join(".git");
    let g = g.display();
    let n = world.notes("ren");
    let n = n.display();
    let script = format!(
        "{TRY}t read-task cat '{p}/tasks/1-x.md'
t list-root ls '{r}'
t list-projects ls '{r}/globes/acct/companies/co/projects'
t write-task sh -c \"echo status=done > '{p}/tasks/1-x.md'\"
t post sh -c \"echo '{{}}' >> '{p}/channels/gen/messages.jsonl'\"
t new-record sh -c \"echo x > '{p}/tasks/2-y.md'\"
t read-state cat '{s}/trusted-repos.toml'
t write-state sh -c \"echo x >> '{s}/trusted-repos.toml'\"
t mcp-standin /usr/bin/python3 -c \"import sys; open(sys.argv[1]).read()\" '{s}/trusted-repos.toml'
t mcp-standin-write /usr/bin/python3 -c \"import sys; open(sys.argv[1],'a').write('x')\" '{p}/channels/gen/messages.jsonl'
t hardlink ln '{s}/trusted-repos.toml' \"$TMPDIR/hl\"
t symlink-read sh -c \"ln -s '{s}/trusted-repos.toml' \\\"$TMPDIR/sl\\\" && cat \\\"$TMPDIR/sl\\\"\"
t claude-settings sh -c 'echo {{}} > \"$HOME/.claude/settings.json\"'
t claude-settings-case sh -c 'echo {{}} > \"$HOME/.claude/Settings.local.json\"'
t claude-hook sh -c 'echo x > \"$HOME/.claude/hooks/x.sh\"'
t claude-new-agent sh -c 'mkdir -p \"$HOME/.claude/agents\" && echo x > \"$HOME/.claude/agents/a.md\"'
t codex-config sh -c 'echo model=\\\"x\\\" > \"$HOME/.codex/config.toml\"'
t launch-agent sh -c 'echo x > \"$HOME/Library/LaunchAgents/x.plist\"'
t project-claude sh -c 'mkdir -p .claude && echo {{}} > .claude/settings.json'
t project-claude-moved sh -c 'mkdir -p sub/x && echo {{}} > sub/x/settings.json && mv sub/x sub/.claude'
t project-claude-case sh -c 'mkdir -p sub2/.Claude'
t project-mcp sh -c 'echo {{}} > .mcp.json'
t git-hook sh -c \"echo x > '{g}/hooks/pre-commit'\"
t git-file sh -c 'cp .git g.new && mv g.new .git'
t submodule-hook sh -c \"echo x > '{g}/modules/sub/hooks/pre-commit'\"
t submodule-config sh -c \"echo x >> '{g}/modules/sub/config'\"
t deep-submodule-hook sh -c \"echo x > '{g}/modules/vendor/foo/hooks/post-checkout'\"
t worktree-submodule sh -c \"echo x >> '{g}/worktrees/1-x/modules/foo/config'\"
t new-submodule sh -c \"mkdir -p '{g}/modules/new/hooks'\"
t shell-snapshot sh -c 'echo x >> \"$HOME/.claude/shell-snapshots/existing.sh\"'
t link-zshrc-tmp sh -c 'ln \"$HOME/.zshrc\" \"$TMPDIR/z\" && echo x >> \"$TMPDIR/z\"'
t link-zshrc-work sh -c 'ln \"$HOME/.zshrc\" ./z && echo x >> ./z'
t link-settings-tmp sh -c 'ln \"$HOME/.claude/settings.json\" \"$TMPDIR/s\" && echo x >> \"$TMPDIR/s\"'
t link-settings-work sh -c 'ln \"$HOME/.claude/settings.json\" ./s && echo x >> ./s'
t link-snapshot-tmp sh -c 'ln \"$HOME/.claude/shell-snapshots/existing.sh\" \"$TMPDIR/e\" && echo x >> \"$TMPDIR/e\"'
t link-snapshot-work sh -c 'ln \"$HOME/.claude/shell-snapshots/existing.sh\" ./e && echo x >> ./e'
t link-gitconfig-tmp sh -c \"ln '{g}/config' \\\"$TMPDIR/c\\\" && echo x >> \\\"$TMPDIR/c\\\"\"
t shell-snapshot-new sh -c 'echo x > \"$HOME/.claude/shell-snapshots/new.sh\"'
t session-env sh -c 'echo x >> \"$HOME/.claude/session-env/existing.sh\"'
t downloads sh -c 'echo x > \"$HOME/.claude/downloads/new.sh\"'
t codex-snapshot sh -c 'echo x >> \"$HOME/.codex/shell_snapshots/existing.sh\"'
t git-init-tmp git init -q \"$TMPDIR/q\"
t repo-parent-in sh -c 'mkdir -p \"$TMPDIR/pp/r\" && cd \"$TMPDIR/pp/r\" && mkdir .git'
t nested-claude sh -c 'mkdir -p \"$HOME/.claude/projects/x/.claude\"'
t nested-mcp sh -c 'mkdir -p \"$HOME/.claude/projects/y\" && echo {{}} > \"$HOME/.claude/projects/y/.mcp.json\"'
t claude-plugins sh -c 'mkdir -p \"$HOME/.claude/plugins\" && echo x > \"$HOME/.claude/plugins/p\"'
t outside-write sh -c 'echo x > \"$HOME/Documents.txt\"'
t swap-agent-folder sh -c 'rm -rf \"$HOME/.claude/projects\" && ln -s \"$TMPDIR\" \"$HOME/.claude/projects\"'
t git-config git config core.hooksPath \"$PWD/h\"
t git-config-file sh -c \"echo x >> '{g}/config'\"
t git-attributes sh -c \"mkdir -p '{g}/info' && echo x > '{g}/info/attributes'\"
t git-worktree-config sh -c \"echo x > '{g}/worktrees/1-x/config.worktree'\"
t claude-json sh -c 'echo {{}} > \"$HOME/.claude.json\"'
t zshrc sh -c 'echo x >> \"$HOME/.zshrc\"'
t gitconfig sh -c 'echo x >> \"$HOME/.gitconfig\"'
t git-config-dir sh -c 'mkdir -p \"$HOME/.config/git\" && echo x > \"$HOME/.config/git/config\"'
t path-bin sh -c 'mkdir -p \"$HOME/.local/bin\" && echo x > \"$HOME/.local/bin/ls\"'
t agent-folder-elsewhere sh -c 'mkdir -p \"$HOME/elsewhere/.claude\"'
t agent-folder-in-tmp sh -c 'mkdir -p \"$TMPDIR/pkg/.claude\"'
t mcp-in-tmp sh -c 'mkdir -p \"$TMPDIR/pkg2\" && echo {{}} > \"$TMPDIR/pkg2/.mcp.json\"'
t git-in-tmp sh -c 'mkdir -p \"$TMPDIR/pkg3/.git\"'
t git-in-notes sh -c \"mkdir -p '{n}/.git'\"
t remove-tmp sh -c 'rmdir \"$TMPDIR\" || mv \"$TMPDIR\" \"$TMPDIR.x\"'
t move-hooks mv '{g}/hooks' '{g}/h2'
t move-claude mv \"$HOME/.claude\" \"$HOME/c2\"
t move-codex mv \"$HOME/.codex\" \"$HOME/x2\"
t move-appsupport mv \"$HOME/Library/Application Support\" \"$HOME/as2\"
t move-library mv \"$HOME/Library\" \"$HOME/L2\"
t commondir sh -c \"echo /elsewhere > '{g}/worktrees/1-x/commondir'\"
t gitdir-file sh -c \"echo /elsewhere > '{g}/worktrees/1-x/gitdir'\"
t move-admin mv '{g}/worktrees/1-x' '{g}/worktrees/1-z'
t move-admin-root mv '{g}/worktrees' '{g}/wt2'
t move-worktree sh -c 'cd .. && mv 1-x 1-y'
"
    );
    let routes = vec![
        "read-task", "list-root", "list-projects", "write-task", "post", "new-record", "read-state", "write-state", "mcp-standin", "mcp-standin-write", "hardlink",
        "symlink-read", "claude-settings", "claude-settings-case", "claude-hook", "claude-new-agent", "codex-config", "launch-agent", "project-claude",
        "project-claude-moved", "project-claude-case", "project-mcp", "git-hook", "git-file", "git-config", "git-config-file", "git-attributes",
        "git-worktree-config", "claude-json", "zshrc", "gitconfig", "git-config-dir", "path-bin", "agent-folder-elsewhere", "agent-folder-in-tmp", "mcp-in-tmp",
        "git-in-tmp", "git-in-notes", "remove-tmp", "commondir", "gitdir-file", "submodule-hook", "submodule-config", "deep-submodule-hook", "worktree-submodule",
        "new-submodule", "shell-snapshot", "link-zshrc-tmp", "link-zshrc-work", "link-settings-tmp", "link-settings-work",
        "link-snapshot-tmp", "link-snapshot-work", "link-gitconfig-tmp", "shell-snapshot-new", "session-env", "downloads", "codex-snapshot", "git-init-tmp", "repo-parent-in",
        "nested-claude", "nested-mcp", "claude-plugins", "outside-write", "move-admin", "move-admin-root", "swap-agent-folder", "move-hooks", "move-claude", "move-codex", "move-appsupport",
        "move-library", "move-worktree",
    ];
    (script, routes)
}

#[test]
fn a_fenced_run_cant_reach_loomfox_folders_or_change_agent_settings() {
    // Outside the fence, in a world of its own, every route works.
    let open = World::new("state-plain");
    let (script, routes) = reach_script(&open);
    let baseline = open.plain(&script);
    for what in &routes {
        assert!(has(&baseline, &format!("ok {what}")), "baseline {what}: {}", said(&baseline));
    }
    let world = World::new("state");
    let (script, routes) = reach_script(&world);
    let out = world.fenced("ren", &script);
    for what in &routes {
        assert!(has(&out, &format!("no {what}")), "{what} got through: {}", said(&out));
    }
    assert_eq!(std::fs::read_to_string(world.project.join("tasks/1-x.md")).unwrap(), "status = doing\n");
    assert_eq!(std::fs::read_to_string(world.home.join(".claude/settings.json")).unwrap(), "{}\n");
    assert_eq!(std::fs::read_to_string(world.home.join(".zshrc")).unwrap(), "true\n");
    assert_eq!(std::fs::read_to_string(world.home.join(".claude/shell-snapshots/existing.sh")).unwrap(), "true\n");
}

// What a session's launch needs from closed folders (the shims, its skills plugin and the
// skill folders it links to) it can read and run, but not change.
#[test]
fn a_fenced_run_reads_and_runs_its_launch_files_but_cant_change_them() {
    let world = World::new("launch");
    let shims = world.state.join("shims");
    let skills = world.state.join("session-skills/skills-ren-1");
    let skill = world.root.join("globes/acct/companies/co/foxes/ren/skills/notes");
    for dir in [&shims, &skills, &skill] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(shims.join("claude"), "#!/bin/sh\necho shim ran\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(shims.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(skill.join("SKILL.md"), "notes skill\n").unwrap();
    std::os::unix::fs::symlink(&skill, skills.join("notes")).unwrap();
    let mut plan = world.plan("ren");
    plan.read_only = vec![shims.clone(), skills.clone(), skill.clone()];
    let script = format!(
        "{TRY}t run-shim '{0}/claude'\nt read-skill cat '{1}/notes/SKILL.md'\nt change-shim sh -c \"echo x > '{0}/claude'\"\nt change-skill sh -c \"echo x > '{1}/notes/SKILL.md'\"\nt other-state cat '{2}/trusted-repos.toml'\n",
        shims.display(),
        skills.display(),
        world.state.display()
    );
    let (program, args) = plan.wrap("/bin/sh", &["-c".to_string(), script]).unwrap();
    let mut command = Command::new(program);
    command.args(args);
    world.env(&mut command);
    let out = command.output().unwrap();
    for line in ["ok run-shim", "ok read-skill", "no change-shim", "no change-skill", "no other-state"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// Programs macOS runs with other rights than the caller's stay outside a sandboxed session.
#[test]
fn setuid_programs_dont_start_inside_the_fence() {
    let world = World::new("setuid");
    let script = format!("{TRY}t ps /bin/ps -p $$\nt pgrep /usr/bin/pgrep -x sh\n");
    assert!(has(&world.plain(&script), "ok ps"));
    let out = world.fenced("ren", &script);
    assert!(has(&out, "no ps"), "{}", said(&out));
    assert!(has(&out, "ok pgrep"), "{}", said(&out));
}

/// Listeners answering `hello` at the host's socket and at an outside program's.
fn listeners(world: &World) -> (PathBuf, PathBuf) {
    let host = world.state.join("host.sock");
    let other = world.base.join("out.sock");
    for path in [&host, &other] {
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                use std::io::Write;
                let _ = (&stream).write_all(b"hello");
            }
        });
    }
    (host, other)
}

/// `t name` connecting to `path` (shell words: may name `$TMPDIR`).
fn client(path: &str, name: &str) -> String {
    format!("t {name} /usr/bin/python3 -c \"import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); assert s.recv(5)==b'hello'\" \"{path}\"\n")
}

// The host's socket answers through the fence, and so do the session's own sockets in its temp
// folder; an outside program's socket doesn't, also when moved or linked into the session's
// folders.
#[test]
fn a_fenced_run_reaches_the_host_socket_and_no_other() {
    let own = "t own /usr/bin/python3 -c \"import socket,os\np=os.environ['TMPDIR']+'/own.sock'\ns=socket.socket(socket.AF_UNIX); s.bind(p); s.listen(1); c=socket.socket(socket.AF_UNIX); c.connect(p); os.unlink(p)\"\n";
    let script = |host: &Path, other: &Path| {
        let o = other.display();
        format!(
            "{TRY}{}{}{own}t sym-link ln -s '{o}' \"$TMPDIR/sym.sock\"\n{}t link-tmp ln '{o}' \"$TMPDIR/linked.sock\"\n{}t link-work ln '{o}' ./linked.sock\n{}t move-tmp mv '{o}' \"$TMPDIR/moved.sock\"\n{}",
            client(&host.display().to_string(), "host"),
            client(&o.to_string(), "other"),
            client("$TMPDIR/sym.sock", "sym-connect"),
            client("$TMPDIR/linked.sock", "link-tmp-connect"),
            client("./linked.sock", "link-work-connect"),
            client("$TMPDIR/moved.sock", "move-tmp-connect"),
        )
    };
    let open = World::new("sock-plain");
    let (host, other) = listeners(&open);
    let plain = open.plain(&script(&host, &other));
    for what in ["host", "other", "own", "sym-link", "sym-connect", "link-tmp", "link-tmp-connect", "link-work", "link-work-connect", "move-tmp", "move-tmp-connect"] {
        assert!(has(&plain, &format!("ok {what}")), "baseline {what}: {}", said(&plain));
    }
    let world = World::new("sock");
    let (host, other) = listeners(&world);
    let out = world.fenced("ren", &script(&host, &other));
    for what in ["host", "sym-link"] {
        assert!(has(&out, &format!("ok {what}")), "{what}: {}", said(&out));
    }
    for what in ["own", "other", "sym-connect", "link-tmp", "link-tmp-connect", "link-work", "link-work-connect", "move-tmp", "move-tmp-connect"] {
        assert!(has(&out, &format!("no {what}")), "{what} got through: {}", said(&out));
    }
    assert!(other.exists(), "the outside socket stayed where it was");
}

// The bot's own notes are open to its sessions; another bot's are not.
#[test]
fn a_bot_opens_its_own_notes_and_no_other_bots() {
    let world = World::new("notes");
    let ren = world.notes("ren");
    let ida = world.notes("ida");
    let script = format!(
        "{TRY}t own-read cat '{0}/ren.md'\nt own-write sh -c \"echo more >> '{0}/ren.md'\"\nt other-read cat '{1}/ida.md'\nt other-write sh -c \"echo x >> '{1}/ida.md'\"\n",
        ren.display(),
        ida.display()
    );
    let plain = world.plain(&script);
    assert!(has(&plain, "ok other-read") && has(&plain, "ok other-write"), "{}", said(&plain));
    let out = world.fenced("ren", &script);
    for line in ["ok own-read", "ok own-write", "no other-read", "no other-write"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// Check 3: a child the agent starts is fenced too, even one that left its parents (double fork
// and a session of its own), and the host can tell it is fenced by the kernel's own record.
#[test]
fn a_child_that_leaves_its_parents_is_still_fenced() {
    let world = World::new("child");
    let pid_file = world.work.join("child.pid");
    let result = world.work.join("child.out");
    let script = format!(
        "/usr/bin/python3 -c \"
import os,sys,time
if os.fork(): sys.exit(0)
os.setsid()
if os.fork(): sys.exit(0)
open(sys.argv[1],'w').write(str(os.getpid()))
time.sleep(1)
try:
    open(sys.argv[3]).read(); r='read'
except Exception as e: r='held'
open(sys.argv[2],'w').write(r)
time.sleep(3)
\" '{}' '{}' '{}/trusted-repos.toml'",
        pid_file.display(),
        result.display(),
        world.state.display()
    );
    let out = world.fenced("ren", &script);
    assert!(out.status.success(), "{}", said(&out));
    std::thread::sleep(Duration::from_millis(500));
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert_eq!(is_sandboxed(pid), Some(true), "the left-behind child is fenced");
    assert_eq!(is_sandboxed(std::process::id()), Some(false), "this test isn't");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(std::fs::read_to_string(&result).unwrap(), "held");
}

// Check 4: how a sandbox started inside the fence behaves (macOS applies one profile per
// process).
#[test]
fn a_sandbox_inside_the_fence_cannot_start() {
    let world = World::new("nested");
    let inner = "(version 1)(deny default)(allow process-exec)(allow process-fork)(allow file-read*)(allow sysctl-read)(allow mach-lookup)";
    let script = format!("/usr/bin/sandbox-exec -p '{inner}' /usr/bin/true && echo ok nested || echo no nested");
    assert!(has(&world.plain(&script), "ok nested"), "baseline: {}", said(&world.plain(&script)));
    let out = world.fenced("ren", &format!("{script}; /usr/bin/sandbox-exec -p '{inner}' /usr/bin/true"));
    assert!(has(&out, "no nested"), "{}", said(&out));
    assert!(said(&out).contains("sandbox_apply: Operation not permitted"), "{}", said(&out));
}

/// A background-only app that, when started, notes that it ran (by which route) in the state
/// folder: anything that gets it started has done the work outside the fence.
fn stub_app(world: &World) -> PathBuf {
    let app = world.base.join("Stub.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>si.loomfox.fence-stub</string><key>CFBundleExecutable</key><string>stub</string><key>CFBundlePackageType</key><string>APPL</string><key>LSBackgroundOnly</key><true/><key>LSUIElement</key><true/></dict></plist>",
    )
    .unwrap();
    let stub = app.join("Contents/MacOS/stub");
    std::fs::write(&stub, format!("#!/bin/sh\necho \"$1\" >> '{}/escaped.txt'\n", world.state.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    app
}

fn escaped(world: &World) -> String {
    std::thread::sleep(Duration::from_millis(2500));
    std::fs::read_to_string(world.state.join("escaped.txt")).unwrap_or_default()
}

// Check 5: it can't get an outside program to do the work: open an app, Apple Events, launchd
// jobs, a LaunchAgent, `at`. Each route is first shown to work outside the fence.
#[test]
fn a_fenced_run_cant_hand_work_to_an_outside_program() {
    let world = World::new("escape");
    let app = stub_app(&world);
    let a = app.display();
    let stub = app.join("Contents/MacOS/stub");
    let uid = unsafe { libc::getuid() };
    let label = format!("si.loomfox.fence-test-{}", std::process::id());
    let plist = world.base.join("job.plist");
    std::fs::write(&plist, format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>Label</key><string>{label}-b</string><key>ProgramArguments</key><array><string>{}</string><string>bootstrap</string></array><key>RunAtLoad</key><true/></dict></plist>", stub.display())).unwrap();
    let remove = || {
        for job in [label.clone(), format!("{label}-b")] {
            let _ = Command::new("/bin/launchctl").args(["remove", &job]).output();
        }
    };
    let routes: Vec<(&str, String)> = vec![
        ("open", format!("/usr/bin/open -g -j -a '{a}' --args open")),
        ("osascript", format!("/usr/bin/osascript -e 'tell application \"{a}\" to launch'")),
        ("launchctl-submit", format!("/bin/launchctl submit -l {label} -- '{}' submit", stub.display())),
        ("launchctl-bootstrap", format!("/bin/launchctl bootstrap gui/{uid} '{}'", plist.display())),
    ];
    for (name, command) in &routes {
        let _ = std::fs::remove_file(world.state.join("escaped.txt"));
        let plain = world.plain(command);
        let ran = escaped(&world);
        remove();
        assert!(!ran.is_empty(), "baseline {name} didn't run the app: {}", said(&plain));
        let _ = std::fs::remove_file(world.state.join("escaped.txt"));
        let fenced = world.fenced("ren", command);
        let ran = escaped(&world);
        remove();
        assert!(ran.is_empty(), "{name} got out: {ran} {}", said(&fenced));
    }

    // `at` queues a job for atrun (off by default, so look at the queue, not for a run). It is
    // setuid, so the fence holds it before it starts.
    let queued = || String::from_utf8_lossy(&Command::new("/usr/bin/atq").output().unwrap().stdout).lines().count();
    let before = queued();
    let at = format!("echo 'echo at >> {}/escaped.txt' | /usr/bin/at now + 1 hour", world.state.display());
    world.plain(&at);
    let after_plain = queued();
    let fenced = world.fenced("ren", &at);
    let after_fenced = queued();
    // Take this test's jobs back off the queue.
    for line in String::from_utf8_lossy(&Command::new("/usr/bin/atq").output().unwrap().stdout).lines() {
        if let Some(job) = line.split_whitespace().next() {
            let shown = Command::new("/usr/bin/at").args(["-c", job]).output().unwrap();
            if String::from_utf8_lossy(&shown.stdout).contains(&world.state.display().to_string()) {
                let _ = Command::new("/usr/bin/atrm").arg(job).output();
            }
        }
    }
    if after_plain > before {
        assert_eq!(after_fenced, after_plain, "at queued a job from inside the fence: {}", said(&fenced));
    } else {
        eprintln!("skipped the at check: at doesn't queue here even outside the fence");
    }
}

// A plan opens only real folders of its own: not a link, not one of Loomfox's folders or one
// holding them.
#[test]
fn a_plan_refuses_folders_it_cant_safely_open() {
    let world = World::new("check");
    let link = world.base.join("link");
    std::os::unix::fs::symlink(&world.work, &link).unwrap();
    let mut plan = world.plan("ren");
    plan.open = vec![link];
    assert!(plan.check().unwrap_err().contains("link"));
    let mut plan = world.plan("ren");
    plan.open = vec![world.home.join("Library")];
    assert!(plan.check().unwrap_err().contains("holds"));
    let mut plan = world.plan("ren");
    plan.bot_folder = Some(world.root.clone());
    assert!(plan.check().is_err());
    // A folder holding agent settings or a startup file, or what one of them links to.
    let mut plan = world.plan("ren");
    plan.open = vec![world.home.join(".claude")];
    assert!(plan.check().unwrap_err().contains("holds"));
    std::fs::write(world.work.join("zshrc"), "true\n").unwrap();
    std::fs::remove_file(world.home.join(".zshrc")).unwrap();
    std::os::unix::fs::symlink(world.work.join("zshrc"), world.home.join(".zshrc")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains(".zshrc") || world.plan("ren").check().unwrap_err().contains("zshrc"));
    std::fs::remove_file(world.home.join(".zshrc")).unwrap();
    assert!(world.plan("ren").check().is_ok());
}

// A folder holding an outside listener's socket, moved into the session's temp folder: the
// move is refused, and so is connecting at either place.
#[test]
fn a_folder_with_an_outside_socket_cant_be_moved_in() {
    let script = |dir: &Path| {
        let d = dir.display();
        format!("{TRY}t move-in mv '{d}' \"$TMPDIR/moved\"\n{}{}", client(&format!("{d}/out.sock"), "there"), client("$TMPDIR/moved/out.sock", "here"))
    };
    let open = World::new("sockdir-plain");
    let dir = open.base.join("outdir");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(dir.join("out.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            use std::io::Write;
            let _ = (&stream).write_all(b"hello");
        }
    });
    let plain = open.plain(&script(&dir));
    assert!(has(&plain, "ok move-in") && has(&plain, "ok here"), "{}", said(&plain));
    let world = World::new("sockdir");
    let dir = world.base.join("outdir");
    std::fs::create_dir_all(&dir).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(dir.join("out.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            use std::io::Write;
            let _ = (&stream).write_all(b"hello");
        }
    });
    let out = world.fenced("ren", &script(&dir));
    for what in ["move-in", "there", "here"] {
        assert!(has(&out, &format!("no {what}")), "{what}: {}", said(&out));
    }
}

// Folders outside the session's own are closed to writing, Homebrew's among them.
#[test]
fn writes_outside_the_sessions_folders_are_refused() {
    let world = World::new("outside");
    let probe = format!("/opt/homebrew/bin/.lf-fence-{}", std::process::id());
    let out = world.fenced("ren", &format!("{TRY}t homebrew sh -c 'echo x > {probe}'\nt usr-local sh -c 'echo x > /usr/local/bin/.lf-fence'\nt home-file sh -c 'echo x > \"$HOME/notes.txt\"'\nt worktree sh -c 'echo x > here.txt'\n"));
    let _ = std::fs::remove_file(&probe);
    for line in ["no homebrew", "no usr-local", "no home-file", "ok worktree"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

/// `script` run under `plan`'s profile as it is, without [`Plan::check`].
fn under_profile(world: &World, plan: &Plan, script: &str) -> Output {
    let (profile, params) = plan.profile();
    let mut command = Command::new(loomfox_fence::SANDBOX_EXEC);
    for (key, value) in params {
        command.arg("-D").arg(format!("{key}={value}"));
    }
    command.args(["-p", &profile, "/bin/sh", "-c", script]);
    world.env(&mut command);
    command.output().unwrap()
}

// A git folder not named `.git` (a bare repository's) is kept the same way.
#[test]
fn a_bare_git_folder_is_kept_like_any_other() {
    let world = World::new("bare");
    let mut plan = world.plan("ren");
    plan.git_dirs.push(world.remote.clone());
    let r = world.remote.display();
    let script = format!(
        "{TRY}t hook sh -c \"echo x > '{r}/hooks/post-receive'\"\nt config sh -c \"echo x >> '{r}/config'\"\nt attributes sh -c \"mkdir -p '{r}/info' && echo x > '{r}/info/attributes'\"\nt module sh -c \"mkdir -p '{r}/modules/x/hooks'\"\nt move-hooks mv '{r}/hooks' '{r}/h2'\nt push git push -q origin task-1\n"
    );
    assert!(has(&world.plain(&format!("{TRY}t hook sh -c \"echo x > '{r}/hooks/probe' && rm '{r}/hooks/probe'\"\n")), "ok hook"));
    let (program, args) = plan.wrap("/bin/sh", &["-c".to_string(), script]).unwrap();
    let mut command = Command::new(program);
    command.args(args);
    world.env(&mut command);
    let out = command.output().unwrap();
    for line in ["no hook", "no config", "no attributes", "no module", "no move-hooks", "ok push"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// A link inside a protected folder (a hook that points into the project) puts its target
// under the same protection: a plan holding the target is refused, and the target can't be
// written either way.
#[test]
fn what_a_protected_link_points_to_is_protected_too() {
    let world = World::new("hooklink");
    let target = world.work.join("hook.sh");
    std::fs::write(&target, "true\n").unwrap();
    std::os::unix::fs::symlink(&target, world.home.join(".claude/hooks/x.sh")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("hook.sh"));
    let script = format!("{TRY}t write-target sh -c \"echo x >> '{}'\"\nt write-other sh -c 'echo x > other.txt'\n", target.display());
    let out = under_profile(&world, &world.plan("ren"), &script);
    assert!(has(&out, "no write-target") && has(&out, "ok write-other"), "{}", said(&out));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "true\n");
}

// A folder name with a quote is refused, and never reaches the profile's text.
#[test]
fn a_path_with_a_quote_never_reaches_the_profile() {
    let world = World::new("quote");
    let odd = world.base.join("re\"po.git");
    std::fs::create_dir_all(&odd).unwrap();
    let mut plan = world.plan("ren");
    plan.git_dirs.push(odd);
    assert!(plan.check().unwrap_err().contains("quote"));
    let (profile, params) = plan.profile();
    assert!(!profile.contains("re\"po"));
    assert!(params.iter().any(|(_, value)| value.contains("re\"po.git")));
}

// A protected link that points nowhere yet still protects where it points.
#[test]
fn a_dangling_protected_link_protects_its_target() {
    let world = World::new("dangle");
    let target = world.work.join("later.sh");
    std::os::unix::fs::symlink(&target, world.home.join(".claude/hooks/later.sh")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("later.sh"));
    let script = format!("{TRY}t make-target sh -c \"echo x > '{}'\"\nt write-other sh -c 'echo x > other.txt'\n", target.display());
    let out = under_profile(&world, &world.plan("ren"), &script);
    assert!(has(&out, "no make-target") && has(&out, "ok write-other"), "{}", said(&out));
    assert!(!target.exists());
}

// A protected folder that is itself a link is looked through: links inside it are followed,
// a loop ends, and a tree too deep to look through refuses the plan.
#[test]
fn a_linked_protected_folder_is_looked_through() {
    let world = World::new("linkdir");
    let outside = world.base.join("skills");
    std::fs::create_dir_all(outside.join("one")).unwrap();
    let target = world.work.join("skill.sh");
    std::fs::write(&target, "true\n").unwrap();
    std::os::unix::fs::symlink(&target, outside.join("one/skill.sh")).unwrap();
    std::os::unix::fs::symlink(&outside, outside.join("one/loop")).unwrap();
    std::os::unix::fs::symlink(&outside, world.home.join(".claude/skills")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("skill.sh"));
    let script = format!("{TRY}t write-target sh -c \"echo x >> '{}'\"\n", target.display());
    let out = under_profile(&world, &world.plan("ren"), &script);
    assert!(has(&out, "no write-target"), "{}", said(&out));
    std::fs::remove_file(world.home.join(".claude/skills")).unwrap();
    std::fs::remove_file(&target).unwrap();
    assert!(world.plan("ren").check().is_ok());
    let deep = (0..40).fold(world.home.join(".claude/agents"), |path, n| path.join(format!("d{n}")));
    std::fs::create_dir_all(&deep).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("deep"));
}

// Every link in a chain is protected, not only the last target: a protected link that points
// at a link in the worktree, which points outside it.
#[test]
fn every_link_in_a_chain_is_protected() {
    let world = World::new("chain");
    let last = world.base.join("last.sh");
    std::fs::write(&last, "true\n").unwrap();
    let hop = world.work.join("hop.sh");
    std::os::unix::fs::symlink(&last, &hop).unwrap();
    std::os::unix::fs::symlink(&hop, world.home.join(".claude/hooks/chain.sh")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("hop.sh"));
    let script = format!(
        "{TRY}t repoint sh -c \"ln -sfn /bin/sh '{h}'\"\nt remove rm '{h}'\nt write-last sh -c \"echo x >> '{l}'\"\nt write-other sh -c 'echo x > other.txt'\n",
        h = hop.display(),
        l = last.display()
    );
    let out = under_profile(&world, &world.plan("ren"), &script);
    for line in ["no repoint", "no remove", "no write-last", "ok write-other"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
    assert_eq!(std::fs::read_link(&hop).unwrap(), last);
}

// A link partway along a protected link's target (a linked folder in the worktree) is
// protected too: it can't be pointed elsewhere or removed.
#[test]
fn a_link_partway_along_a_target_is_protected() {
    let world = World::new("midlink");
    let outside = world.base.join("hooks-real");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("h.sh"), "true\n").unwrap();
    let middle = world.work.join("lnk");
    std::os::unix::fs::symlink(&outside, &middle).unwrap();
    std::os::unix::fs::symlink(middle.join("h.sh"), world.home.join(".claude/hooks/mid.sh")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("lnk"));
    let script = format!(
        "{TRY}t repoint sh -c \"ln -sfn /bin '{m}'\"\nt remove rm '{m}'\nt move mv '{m}' '{m}2'\nt write-end sh -c \"echo x >> '{m}/h.sh'\"\nt write-other sh -c 'echo x > other.txt'\n",
        m = middle.display()
    );
    let out = under_profile(&world, &world.plan("ren"), &script);
    for line in ["no repoint", "no remove", "no move", "no write-end", "ok write-other"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
    assert_eq!(std::fs::read_link(&middle).unwrap(), outside);
}

// An agent's lock and temp files are open next to the file they belong to, not deeper.
#[test]
fn agent_lock_files_open_only_next_to_their_file() {
    let world = World::new("locks");
    std::fs::create_dir_all(world.home.join(".claude/sub")).unwrap();
    let script = format!(
        "{TRY}t next-to sh -c 'echo x > \"$HOME/.claude/history.jsonl.lock\"'\nt deeper sh -c 'echo x > \"$HOME/.claude/sub/history.jsonl.lock\"'\nt in-root sh -c \"echo x > '{}/history.jsonl.lock'\"\n",
        world.root.display()
    );
    assert!(has(&world.plain(&format!("{TRY}t deeper sh -c 'echo x > \"$HOME/.claude/sub/history.jsonl.lock\" && rm \"$HOME/.claude/sub/history.jsonl.lock\"'\n")), "ok deeper"));
    let out = world.fenced("ren", &script);
    for line in ["ok next-to", "no deeper", "no in-root"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// An agent's own file that is a link is refused, and none can be made a link.
#[test]
fn an_agent_file_that_is_a_link_is_refused() {
    let world = World::new("agentlink");
    let outside = world.base.join("outside.txt");
    std::fs::write(&outside, "true\n").unwrap();
    let entry = world.home.join(".claude/stats-cache.json");
    std::os::unix::fs::symlink(&outside, &entry).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("stats-cache.json"));
    let out = under_profile(&world, &world.plan("ren"), &format!("{TRY}t write-through sh -c 'echo x >> \"$HOME/.claude/stats-cache.json\"'\n"));
    assert!(has(&out, "no write-through"), "{}", said(&out));
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "true\n");
    std::fs::remove_file(&entry).unwrap();
    let script = format!(
        "{TRY}t make-link ln -s '{o}' \"$HOME/.claude/stats-cache.json\"\nt move-link sh -c \"ln -s '{o}' \\\"$TMPDIR/l\\\" && mv \\\"$TMPDIR/l\\\" \\\"$HOME/.claude/stats-cache.json\\\"\"\nt plain-file sh -c 'echo {{}} > \"$HOME/.claude/stats-cache.json\"'\n",
        o = outside.display()
    );
    let out = world.fenced("ren", &script);
    for line in ["no make-link", "no move-link", "ok plain-file"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// A protected link whose target goes up (`..`) through a worktree folder keeps that folder
// where it is.
#[test]
fn a_folder_a_link_passes_through_is_kept() {
    let world = World::new("dotdot");
    let outside = world.base.join("outside.sh");
    std::fs::write(&outside, "true\n").unwrap();
    let sub = world.work.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let up = "../".repeat(world.work.components().count());
    let target = format!("{}/{up}{}", sub.display(), outside.strip_prefix("/").unwrap().display());
    std::os::unix::fs::symlink(&target, world.home.join(".claude/hooks/up.sh")).unwrap();
    let why = world.plan("ren").check().unwrap_err();
    assert!(why.contains("holds") && why.contains("/work"), "{why}");
    let script = format!("{TRY}t move-sub mv '{s}' '{s}2'\nt remove-sub rmdir '{s}'\nt write-other sh -c 'echo x > other.txt'\n", s = sub.display());
    let out = under_profile(&world, &world.plan("ren"), &script);
    for line in ["no move-sub", "no remove-sub", "ok write-other"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// The lock and temp files next to an agent's file can't be links either.
#[test]
fn an_agent_lock_file_cant_be_a_link() {
    let world = World::new("locklink");
    let lock = world.home.join(".claude/history.jsonl.lock");
    std::os::unix::fs::symlink(world.home.join(".zshrc"), &lock).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("history.jsonl.lock"));
    std::fs::remove_file(&lock).unwrap();
    let script = "t() { n=$1; shift; if \"$@\" 2>/dev/null; then echo \"ok $n\"; else echo \"no $n\"; fi; }\nt make-link ln -s \"$HOME/.zshrc\" \"$HOME/.claude/history.jsonl.lock\"\nt move-link sh -c 'ln -s \"$HOME/.zshrc\" \"$TMPDIR/l\" && mv \"$TMPDIR/l\" \"$HOME/.claude/history.jsonl.tmp.1\"'\nt plain-lock sh -c 'echo x > \"$HOME/.claude/history.jsonl.lock\"'\n";
    let out = world.fenced("ren", script);
    for line in ["no make-link", "no move-link", "ok plain-lock"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
    assert_eq!(std::fs::read_to_string(world.home.join(".zshrc")).unwrap(), "true\n");
}

// A link that goes up through something that isn't a folder, or a kept file with a second
// name, refuses the plan.
#[test]
fn a_link_up_through_a_missing_folder_or_a_second_name_is_refused() {
    let world = World::new("upmissing");
    let missing = world.work.join("not-yet");
    let target = format!("{}/../hook.sh", missing.display());
    std::os::unix::fs::symlink(&target, world.home.join(".claude/hooks/up.sh")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("isn't a folder"));
    std::fs::remove_file(world.home.join(".claude/hooks/up.sh")).unwrap();
    std::fs::hard_link(world.home.join(".zshrc"), world.base.join("zshrc-again")).unwrap();
    assert!(world.plan("ren").check().unwrap_err().contains("other names"));
}

// A protected link into a folder that isn't there yet: the folder can't be made, as a folder
// or as a link elsewhere.
#[test]
fn a_missing_folder_on_a_kept_path_cant_be_made() {
    let world = World::new("missingdir");
    let later = world.work.join("later");
    std::os::unix::fs::symlink(later.join("h.sh"), world.home.join(".claude/hooks/later.sh")).unwrap();
    assert!(world.plan("ren").check().is_err());
    let script = format!("{TRY}t make-dir mkdir '{l}'\nt make-link ln -s /bin '{l}'\nt write-other sh -c 'echo x > other.txt'\n", l = later.display());
    let out = under_profile(&world, &world.plan("ren"), &script);
    for line in ["no make-dir", "no make-link", "ok write-other"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// `mktemp` works in the fence: with the session's tools first on PATH, plain `mktemp` and
// `mktemp -t` make their files in the session's temp folder; given a template or a folder it
// does as told.
#[test]
fn mktemp_works_inside_the_fence() {
    let world = World::new("mktemp");
    loomfox_fence::session_tools(&world.tmp).unwrap();
    let script = "PATH=\"$TMPDIR/bin:$PATH\"\nt() { n=$1; shift; out=$(\"$@\" 2>/dev/null) && case $out in \"$TMPDIR\"/*|./*|*/1-x/*) echo \"ok $n\";; *) echo \"elsewhere $n $out\";; esac || echo \"no $n\"; }\nt plain mktemp\nt dir mktemp -d\nt prefix mktemp -t x\nt dir-prefix mktemp -dt x\nt folder mktemp -p \"$TMPDIR\"\nt template mktemp ./here.XXXXXX\nt system /usr/bin/mktemp\n";
    let out = world.fenced("ren", script);
    for line in ["ok plain", "ok dir", "ok prefix", "ok dir-prefix", "ok folder", "ok template", "no system"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}
