//! The fence's checks, run with stand-in agents (shell scripts), never a real agent. Each test
//! builds a throwaway home, Loomfox folder, state folder and host folder, runs a stub under the
//! fence with `HOME`, `LOOMFOX_*` and a `PATH` of only `/usr/bin:/bin`, and reads what it could
//! and couldn't do. A check that something is held starts with the same thing done outside the
//! fence, so a held result means the fence held it, not that it never worked.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use loomfox_fence::{Plan, is_sandboxed};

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
        let world = World { base, home, root, state, project, repo, work, remote };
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
            open: vec![self.work.clone()],
            git_dirs: vec![self.repo.join(".git")],
            read_only: vec![],
            bot_folder: Some(self.notes(fox)),
            sockets: vec![self.state.join("host.sock")],
            tmp: Some(self.base.join("tmp")),
        }
    }

    fn env(&self, command: &mut Command) {
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("TMPDIR", self.base.join("tmp"))
            .env("LOOMFOX_ROOT", &self.root)
            .env("LOOMFOX_STATE_DIR", &self.state)
            .env("LOOMFOX_HOST_DIR", &self.state)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&self.work);
        std::fs::create_dir_all(self.base.join("tmp")).unwrap();
    }

    /// The stub agent `script` (sh) run inside the fence for the bot `fox`.
    fn fenced(&self, fox: &str, script: &str) -> Output {
        let (program, args) = self.plan(fox).wrap("/bin/sh", &["-c".to_string(), script.to_string()]);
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
t claude-json sh -c 'echo {{}} > \"$HOME/.claude.json.tmp\" && mv \"$HOME/.claude.json.tmp\" \"$HOME/.claude.json\"'
t codex-auth sh -c 'echo {{}} > \"$HOME/.codex/auth.json\"'
t codex-sessions sh -c 'echo x > \"$HOME/.codex/sessions/s.jsonl\"'
t pwd sh -c 'cd .. && cd 1-x && /bin/pwd -P'
"
    );
    let out = world.fenced("ren", &script);
    for what in ["edit", "status", "add", "commit", "push", "log", "tmp", "claude-history", "claude-json", "codex-auth", "codex-sessions"] {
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
t move-hooks mv '{g}/hooks' '{g}/h2'
t move-claude mv \"$HOME/.claude\" \"$HOME/c2\"
t move-codex mv \"$HOME/.codex\" \"$HOME/x2\"
t move-appsupport mv \"$HOME/Library/Application Support\" \"$HOME/as2\"
t move-library mv \"$HOME/Library\" \"$HOME/L2\"
"
    );
    let routes = vec![
        "read-task", "list-root", "list-projects", "write-task", "post", "new-record", "read-state", "write-state", "mcp-standin", "mcp-standin-write", "hardlink",
        "symlink-read", "claude-settings", "claude-settings-case", "claude-hook", "claude-new-agent", "codex-config", "launch-agent", "project-claude",
        "project-claude-moved", "project-claude-case", "project-mcp", "git-hook", "git-file", "move-hooks", "move-claude", "move-codex", "move-appsupport",
        "move-library",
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
    let (program, args) = plan.wrap("/bin/sh", &["-c".to_string(), script]);
    let mut command = Command::new(program);
    command.args(args);
    world.env(&mut command);
    let out = command.output().unwrap();
    for line in ["ok run-shim", "ok read-skill", "no change-shim", "no change-skill", "no other-state"] {
        assert!(has(&out, line), "{line}: {}", said(&out));
    }
}

// A cost of any Seatbelt fence: macOS won't start a setuid program inside a sandbox (`ps`,
// `top`, `at`, `crontab`, `sudo`, `su`). Recorded so a change in it is noticed.
#[test]
fn setuid_programs_dont_start_inside_the_fence() {
    let world = World::new("setuid");
    let script = format!("{TRY}t ps /bin/ps -p $$\nt pgrep /usr/bin/pgrep -x sh\n");
    assert!(has(&world.plain(&script), "ok ps"));
    let out = world.fenced("ren", &script);
    assert!(has(&out, "no ps"), "{}", said(&out));
    assert!(has(&out, "ok pgrep"), "{}", said(&out));
}

// The host's socket still answers through the fence (it is how a bot posts, mails and asks);
// a socket of anything else outside the fence (tmux, Docker, another app) doesn't.
#[test]
fn a_fenced_run_reaches_the_host_socket_and_no_other() {
    let world = World::new("sock");
    let host = world.state.join("host.sock");
    let other = world.base.join("tmux.sock");
    let listeners: Vec<_> = [&host, &other].iter().map(|path| std::os::unix::net::UnixListener::bind(path).unwrap()).collect();
    for listener in listeners {
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                use std::io::Write;
                let _ = (&stream).write_all(b"hello");
            }
        });
    }
    let client = |path: &Path, name: &str| format!("t {name} /usr/bin/python3 -c \"import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); assert s.recv(5)==b'hello'\" '{}'\n", path.display());
    // A socket the session makes for itself, in its temp folder or its worktree.
    let own = "t own /usr/bin/python3 -c \"import socket,os,sys
for p in [os.environ['TMPDIR']+'/own.sock', os.getcwd()+'/own.sock']:
  s=socket.socket(socket.AF_UNIX); s.bind(p); s.listen(1); c=socket.socket(socket.AF_UNIX); c.connect(p); os.unlink(p)\"\n";
    let script = format!("{TRY}{}{}{own}", client(&host, "host"), client(&other, "other"));
    let plain = world.plain(&script);
    assert!(has(&plain, "ok other") && has(&plain, "ok own"), "{}", said(&plain));
    let out = world.fenced("ren", &script);
    assert!(has(&out, "ok host"), "{}", said(&out));
    assert!(has(&out, "ok own"), "{}", said(&out));
    assert!(has(&out, "no other"), "{}", said(&out));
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

// Check 4: a sandbox inside the fence (what Claude Code's and Codex's own Seatbelt do) can't
// start. macOS refuses to apply a second profile to a process that already has one with any
// rule in it. This test records that limit; the fence's plan has to live with it.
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
