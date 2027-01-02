//! The command tree. `agent-context` describes it as JSON, so every command and option here is
//! documented for agents with no extra work.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(
    name = "loomfox",
    version,
    about = "Loomfox from the command line: companies, projects, bots, tasks and sessions.",
    after_help = "Data lives in LOOMFOX_ROOT (default ~/loomfox); sessions run in the session host \
                  (LOOMFOX_HOST_DIR). Run `loomfox agent-context` for a JSON description of every command."
)]
pub struct Cli {
    /// Print one JSON document instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    /// The company to work in: its id (folder name) or name. Defaults to the only one, else
    /// the one used last.
    #[arg(long, global = true, value_name = "COMPANY")]
    pub company: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Where Loomfox keeps its data, the current company and the session host.
    Status,
    /// Open the Loomfox app.
    Open {
        /// Print what would be opened instead of opening it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Every command and option as JSON, for agents.
    AgentContext,
    /// Companies.
    Company {
        #[command(subcommand)]
        command: CompanyCommand,
    },
    /// Projects in the company.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Bots in the company. The command is `worker`; `fox` is its old name, still accepted.
    #[command(alias = "fox")]
    Worker {
        #[command(subcommand)]
        command: FoxCommand,
    },
    /// Tasks: work on a project, each on its own branch in a code project.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Designs: pages of a product drawn as frames (A, B, C…) for a project. A frame is one
    /// HTML file with its images; the app shows every frame of a page side by side.
    Design {
        #[command(subcommand)]
        command: DesignCommand,
    },
    /// Approvals: decisions bots ask you to make (publishing, hiring, budgets, other calls).
    Approval {
        #[command(subcommand)]
        command: ApprovalCommand,
    },
    /// Connectors (MCP servers) a bot can be given: the built-in list, and a bot's ask for one,
    /// which waits for the user's approval like any other.
    Connector {
        #[command(subcommand)]
        command: ConnectorCommand,
    },
    /// The Loomfox browser, for a bot: open pages, read them, click and fill in forms. Every
    /// step follows the bot's browser rules (Settings › the bot › Browser): it goes ahead, waits
    /// for the user's approval (exit 4), or is refused (exit 3). Needs the app open.
    Browser {
        #[command(subcommand)]
        command: BrowserCommand,
    },
    /// The iOS Simulator, for a bot: list and start devices, tap, swipe, type, press buttons,
    /// open links, take screenshots, and build, install and launch the app from its own
    /// worktree. A bot's first use in a task waits for the user's approval (exit 4); erasing,
    /// location, privacy, sign-in and installing anything else ask every time. Refused, or
    /// the user took over: exit 3. Needs the app open.
    Simulator {
        #[command(subcommand)]
        command: SimulatorCommand,
    },
    /// What bots' sessions cost this month, from Claude Code's transcripts.
    Usage {
        /// A month like 2026-12. Default: this month.
        #[arg(long)]
        month: Option<String>,
    },
    /// Agent sessions in the session host.
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// The Loomfox skill for agents.
    Skills {
        #[command(subcommand)]
        command: SkillsCommand,
    },
    /// Devin cloud: the API key Devin cloud bots sign in with, and the bot itself.
    Devin {
        #[command(subcommand)]
        command: DevinCommand,
    },
    /// The `loomfox` command on the PATH, and the setup the app's onboarding does.
    Setup {
        #[command(subcommand)]
        command: SetupCommand,
    },
    /// Goals: what a group of tasks is for. `--goal N` puts a task under one; `@all` reaches the
    /// sessions working under yours.
    Goal {
        #[command(subcommand)]
        command: GoalCommand,
    },
    /// Running sessions started on tasks (dispatches), and their handles (`dispatch:<n>`).
    Dispatch {
        #[command(subcommand)]
        command: DispatchCommand,
    },
    /// Send a message: to `dispatch:<n>`, `worker:<id>`, `you` (the user), `@all` (the sessions
    /// under your goal), `@project:<id>` or `@company`. It arrives at the end of the receiver's turn.
    Send {
        #[arg(long)]
        to: String,
        #[arg(long, default_value = "")]
        subject: String,
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        /// Read the message from this file (`-` for stdin).
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
        /// The task it is about (a number or id).
        #[arg(long)]
        task: Option<String>,
        /// Stop the receiver's current turn and deliver now.
        #[arg(long)]
        interrupt: bool,
    },
    /// Ask whoever handed you this work; if they aren't running, it goes up the reporting line,
    /// and finally to you. The answer arrives as a message: don't wait or check for it.
    Ask {
        #[arg(long, default_value = "")]
        subject: String,
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
    },
    /// Answer a message by its id (from the `[Reply: …]` line).
    Reply {
        #[arg(long)]
        id: String,
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
    },
    /// Finish this session's task: the report is kept with it, the task moves to Review, your
    /// memory is merged, and whoever handed it out is told.
    Done {
        /// A markdown report of what you did and what is left.
        #[arg(long, value_name = "FILE")]
        report: Option<PathBuf>,
    },
    /// Messages to you from bots: questions, reports and replies.
    Inbox,
    /// Channels: where you and bots talk. An @-mention in a post (`@fern`, `@you`,
    /// `@channel`) messages them, under the same rules as `send`.
    Channel {
        #[command(subcommand)]
        command: ChannelCommand,
    },
    /// Direct messages: a bot's run sends its reply to the user's message with `dm reply`.
    Dm {
        #[command(subcommand)]
        command: DmCommand,
    },
    /// What your phone is shown: what waits on you across all your companies, read from this
    /// Mac and printed each time it changes. It never listens for a phone (only the app does).
    /// Hidden from agent-context and help: it is for people, and refused to agents.
    #[command(hide = true)]
    Bridge {
        /// Print the list once and stop.
        #[arg(long)]
        once: bool,
        /// Seconds between reads while it watches.
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..=3600))]
        every: u64,
    },
    /// Worktrees nobody needs any more: what each cleanup rule matches, and clearing them.
    Cleanup {
        #[command(subcommand)]
        command: CleanupCommand,
    },
    /// Bring projects you already have into the company, linked where they are: the repos in a
    /// folder (`loomfox import folders ~/code`), or what another app knows (`orca`,
    /// `claude-code`, `cursor`, `paseo`, `conductor`). The other app is only read, never changed.
    Import {
        /// `folders`, or the app to read.
        from: String,
        /// With `folders`: the folder to look in (default ~/code).
        dir: Option<PathBuf>,
        /// Only these folders of what was found (by path or name); default all of them.
        #[arg(long = "pick", value_name = "PATH_OR_NAME")]
        pick: Vec<String>,
        /// Leave the app's sessions behind (by default they wait in Code mode, to resume).
        #[arg(long)]
        no_sessions: bool,
        /// Only say what would come.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum CleanupCommand {
    /// Every task and own worktree, the rule it fits and what keeps it. Changes nothing.
    Scan,
    /// Clears the worktrees whose rule is on in Settings › Storage (all rules ship off). Each is
    /// checked again just before; only the folder goes, the task and its branch stay.
    Run {
        /// Only say what would be cleared.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum CompanyCommand {
    /// List the companies.
    List,
    /// A company's projects and bots.
    Show {
        /// Id or name; defaults to the current company.
        company: Option<String>,
    },
    /// The company's skill library, which every bot in it has: add a skill from your skill
    /// library (or the globe's), or remove one.
    Skill {
        #[command(subcommand)]
        command: CompanySkillCommand,
    },
}

#[derive(Subcommand, Debug)]
pub enum CompanySkillCommand {
    /// Add skills from your skill library (~/.agents/skills) or the globe's to the company's.
    Add {
        #[arg(value_name = "SKILL", required = true)]
        names: Vec<String>,
        /// Copy it, to change on its own, rather than link it (a link follows the original).
        #[arg(long)]
        copy: bool,
        /// The channel to record it in. Default: the channel whose post woke this run, if one did.
        #[arg(long)]
        channel: Option<String>,
    },
    /// Remove skills from the company's library.
    Remove {
        #[arg(value_name = "SKILL", required = true)]
        names: Vec<String>,
        #[arg(long)]
        channel: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConnectorCommand {
    /// The connectors list: what can be asked for, by id, and which the company has.
    List,
    /// Ask the user to give a bot a connector from the list. Approving adds it to the company
    /// (if it isn't there) and gives it to the bot at this access level.
    Request {
        /// A connectors list id (`loomfox connector list`).
        #[arg(value_name = "ID")]
        id: String,
        /// read: only reads; ask: asks the user before changing anything; write: reads and writes.
        #[arg(long, value_parser = ["read", "ask", "write"])]
        access: String,
        /// Why the bot needs it, for the user to read.
        #[arg(long)]
        why: String,
        /// The bot to give it to. Default: the bot this session runs as.
        #[arg(long = "for", value_name = "WORKER")]
        fox: Option<String>,
        /// The channel to ask in. Default: the channel whose post woke this run, if one did.
        #[arg(long)]
        channel: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum WorkerSkillCommand {
    /// Give a bot skills from your skill library (~/.agents/skills). It already has the
    /// company's and the globe's.
    Add {
        /// The bot's id.
        #[arg(value_name = "WORKER")]
        fox: String,
        #[arg(value_name = "SKILL", required = true)]
        names: Vec<String>,
        /// Copy it, to change on its own, rather than link it (a link follows the original).
        #[arg(long)]
        copy: bool,
        /// The channel to record it in. Default: the channel whose post woke this run, if one did.
        #[arg(long)]
        channel: Option<String>,
    },
    /// Take skills of its own away from a bot.
    Remove {
        /// The bot's id.
        #[arg(value_name = "WORKER")]
        fox: String,
        #[arg(value_name = "SKILL", required = true)]
        names: Vec<String>,
        #[arg(long)]
        channel: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum KindArg {
    /// A git repository worked on in tasks.
    Code,
    /// A plain folder.
    Folder,
}

#[derive(Subcommand, Debug)]
pub enum ProjectCommand {
    /// List the company's projects.
    List,
    /// A project and its tasks.
    Show {
        /// The project's id.
        project: String,
    },
    /// Create a project.
    Create {
        /// Display name; the id is made from it. With --path or --clone it defaults to the
        /// folder's or the repository's name (" 2", " 3"… when a project has it).
        #[arg(long)]
        name: Option<String>,
        /// Code (git) or folder. Default: code, or folder for --path to a folder without git.
        #[arg(long, value_enum)]
        kind: Option<KindArg>,
        /// Start a new git repository (the default for code projects).
        #[arg(long, conflicts_with_all = ["clone", "path"])]
        init: bool,
        /// Clone this repository URL.
        #[arg(long, value_name = "URL", conflicts_with = "path")]
        clone: Option<String>,
        /// Use this existing folder where it is.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
        /// Trust its hooks too: from your own terminal this is asked in the Loomfox app once the
        /// project is made (Needs you), and done when you say yes there; from a bot it is refused.
        /// Until then git works there with its hooks and filters off.
        #[arg(long)]
        trust_hooks: bool,
    },
    /// Change a project's display name (its id and folder stay).
    Rename {
        /// The project's id.
        project: String,
        /// The new display name.
        #[arg(long)]
        name: String,
    },
    /// Hide a project from the app's sidebar.
    Hide {
        /// The project's id.
        project: String,
    },
    /// Show a hidden project in the sidebar again.
    Unhide {
        /// The project's id.
        project: String,
    },
    /// Let a project's repository run its own hooks and filters: from your own terminal this is
    /// asked in the Loomfox app (Needs you) and done when you say yes there; from a bot it is
    /// refused. Until then git runs there with its hooks and filters off.
    Trust {
        /// The project's id.
        project: String,
    },
    /// Land on main when approved: asked in the Loomfox app from your own terminal (done when you
    /// say yes there), refused from a bot.
    LandOnMain {
        /// The project's id.
        project: String,
        /// Turn it off.
        #[arg(long)]
        off: bool,
    },
    /// Take a project out of Loomfox. Its files stay unless --trash.
    Remove {
        /// The project's id.
        project: String,
        /// Also move the project's folder to the Trash (only for projects Loomfox made; a
        /// folder of your own is never moved).
        #[arg(long)]
        trash: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum FoxCommand {
    /// List the company's bots.
    List,
    /// A bot's profile.
    Show {
        /// The bot's id.
        #[arg(value_name = "WORKER")]
        fox: String,
    },
    /// Ask to hire a bot: files a hire approval, which you approve in the Loomfox app. The bot
    /// waits until then.
    Create {
        /// Display name; the id is made from it.
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        role: String,
        /// A bot id, or `you` (the user).
        #[arg(long, value_name = "WORKER", default_value = "you")]
        reports_to: String,
        /// `sample:0` to `sample:14`, or a PNG, JPEG or WebP file.
        #[arg(long, value_name = "sample:N|PATH")]
        portrait: Option<String>,
        /// Why the company needs it. From a bot, `worker create` files a hire approval for the
        /// user instead of making the bot; this is the reason the user reads.
        #[arg(long, default_value = "")]
        why: String,
        /// A company or globe skill to copy into the bot (repeat for more).
        #[arg(long = "skill", value_name = "NAME")]
        skills: Vec<String>,
        /// A connector it may use, like "Google Drive (read)" (repeat for more).
        #[arg(long = "connector", value_name = "NAME")]
        connectors: Vec<String>,
        /// The new bot's monthly budget in API-equivalent US dollars.
        #[arg(long, value_name = "USD")]
        budget_usd: Option<u32>,
        /// From a bot: the channel to ask in (the user sees the hire there). Default: the
        /// channel whose post woke this run, if one did.
        #[arg(long)]
        channel: Option<String>,
        /// Let its agent (Claude Code, Codex) work in this company's channel folders, and in its
        /// own DM folder, without asking to trust them. Only you can give this, in the Loomfox
        /// app: from your own terminal it is asked there with the hire; from a bot it is refused.
        #[arg(long)]
        trust_folders: bool,
    },
    /// Give a bot skills, or take them away.
    Skill {
        #[command(subcommand)]
        command: WorkerSkillCommand,
    },
    /// Print a bot's soul (its SOUL.md: temperament, voice, values), or with --set write it.
    Soul {
        /// The bot's id.
        #[arg(value_name = "WORKER")]
        fox: String,
        /// A Markdown file to write as its SOUL.md: asked in the Loomfox app from your own terminal
        /// (shown whole, written when you say yes there), refused from a bot.
        #[arg(long, value_name = "FILE")]
        set: Option<PathBuf>,
    },
    /// Change a bot's display name (its id, folder and branches stay).
    Rename {
        /// The bot's id.
        #[arg(value_name = "WORKER")]
        fox: String,
        #[arg(long)]
        name: String,
    },
    /// Change who a bot reports to, or its monthly budget, one at a time: asked in the Loomfox app
    /// from your own terminal (done when you say yes there), refused from a bot.
    Set {
        /// The bot's id.
        #[arg(value_name = "WORKER")]
        fox: String,
        /// A bot id, or `you` (the user).
        #[arg(long, value_name = "WORKER")]
        reports_to: Option<String>,
        /// Its monthly budget in API-equivalent US dollars.
        #[arg(long, value_name = "USD")]
        monthly_usd: Option<f64>,
    },
}

/// Who browses and for which task; every browser step takes these.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct BrowserWho {
    /// The bot whose browser and rules to use. Default: the bot this session runs as, or you
    /// in a session of your own; a session can't name another bot.
    #[arg(long = "worker", value_name = "WORKER")]
    pub worker: Option<String>,
    /// The task the step is for (default: the session's task, `LOOMFOX_TASK`).
    #[arg(long)]
    pub task: Option<String>,
}

/// Who drives the simulator, which device, and why; every simulator step takes these.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct SimulatorWho {
    /// The bot that drives. Default: the bot this session runs as, or you in a session of
    /// your own; a session can't name another bot.
    #[arg(long = "worker", value_name = "WORKER")]
    pub worker: Option<String>,
    /// The task the step is for (default: the session's task, `LOOMFOX_TASK`).
    #[arg(long)]
    pub task: Option<String>,
    /// The device, by name or udid (default: the one the bot's Mobile tab shows, else the
    /// first booted, else the first listed).
    #[arg(long)]
    pub device: Option<String>,
    /// Why you need the simulator, in one line: the user reads it on the approval.
    #[arg(long)]
    pub why: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum SimulatorCommand {
    /// The iOS simulators, on or off, and who uses each.
    List {
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Start the device and show it in the bot's Mobile tab.
    Boot {
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Save the screen as a PNG (default: screenshot.png in the current folder) and print its path.
    Screenshot {
        #[arg(long)]
        out: Option<std::path::PathBuf>,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Tap at a point, in the screen's points from its top left.
    Tap {
        x: f32,
        y: f32,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Swipe from one point to another.
    Swipe {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        /// How long the swipe lasts, in seconds.
        #[arg(long, default_value_t = 0.3)]
        secs: f32,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Type text into the focused field.
    Type {
        text: String,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Press a hardware button: home, lock, side or siri.
    Button {
        name: String,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Open a link (a URL or the app's own scheme) on the device.
    Openurl {
        url: String,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Build the Xcode project in this worktree and install it, or install a built `.app`.
    /// An app from outside the worktree asks the user every time.
    Install {
        #[arg(long)]
        app: Option<std::path::PathBuf>,
        #[command(flatten)]
        who: SimulatorWho,
    },
    /// Launch an installed app by bundle id (default: the one last installed from the worktree).
    Launch {
        bundle_id: Option<String>,
        #[command(flatten)]
        who: SimulatorWho,
    },
}

#[derive(Subcommand, Debug)]
pub enum BrowserCommand {
    /// A bot's (or your) browser rules: sites, what it may do, and the password switches.
    Rules {
        #[arg(long = "worker", value_name = "WORKER")]
        worker: Option<String>,
    },
    /// What the rules say about a step on a page (go, ask or never), without taking it or
    /// asking the user.
    Check {
        /// open, read, back, click, fill, send, pay or download.
        step: String,
        #[arg(long)]
        url: String,
        #[arg(long = "worker", value_name = "WORKER")]
        worker: Option<String>,
    },
    /// Open a page in the bot's browser tab, and print it as text with numbered elements.
    Open {
        url: String,
        #[command(flatten)]
        who: BrowserWho,
    },
    /// The page the bot's browser tab shows now, as text with numbered elements.
    Read {
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Go back a page.
    Back {
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Click an element by its number from `read` (a link, a button, a search box).
    Click {
        target: String,
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Type text into a form field by its number from `read`. Passwords aren't typed this way.
    Fill {
        target: String,
        #[arg(long)]
        text: String,
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Send a form or a message: press its submit button by number.
    Send {
        target: String,
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Pay or buy: press the button that pays, by number. Always asks the user first.
    Pay {
        target: String,
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Download the file a link or button points to, by number.
    Download {
        target: String,
        #[command(flatten)]
        who: BrowserWho,
    },
    /// Sign in on the page: Loomfox types the saved sign-in for its site (you never see the
    /// password). With none saved, the user may sign in for you in the tab.
    SignIn {
        /// Which saved username, when the site has several (the user tells you which).
        #[arg(long = "as", value_name = "USERNAME")]
        account: Option<String>,
        #[command(flatten)]
        who: BrowserWho,
    },
}

#[derive(Subcommand, Debug)]
pub enum DesignCommand {
    /// The company's designs, newest first.
    List,
    /// A design: its pages, their frames (and the one chosen) and the open comments.
    Show {
        /// The design's id.
        design: String,
    },
    /// Start a design for a project, with one empty page.
    Create {
        /// What it is: "Booking form".
        #[arg(long)]
        name: String,
        /// The project it is for, by id.
        #[arg(long)]
        project: String,
        /// Its first page's name. Default: Page 1.
        #[arg(long)]
        page: Option<String>,
        /// Where it was asked for: channel:ID, dm:BOT or task:N.
        #[arg(long, value_name = "WHERE")]
        from: Option<String>,
        /// The post it was asked in, with --from.
        #[arg(long, requires = "from")]
        post: Option<String>,
    },
    /// Name a design (its id stays): one started from a prompt is called "Untitled design" until
    /// you or the bot drawing it names it.
    Rename {
        /// The design's id.
        design: String,
        /// Its new name.
        #[arg(long)]
        name: String,
    },
    /// A design's pages.
    Page {
        #[command(subcommand)]
        command: DesignPageCommand,
    },
    /// Start the next frame of a page (A, B, C…), next to the others, shown as being drawn until
    /// you save it. Prints the frame's letter.
    Draw {
        /// The design's id.
        design: String,
        /// The page's id. Default: the design's only page.
        #[arg(long)]
        page: Option<String>,
        /// What this frame tries, in a few words: "Calmer, two columns".
        #[arg(long)]
        title: Option<String>,
    },
    /// Save an HTML file as a frame of a page and mark it ready. The HTML is cleaned (no
    /// scripts, no event handlers, no outside addresses) and every element gets a layer id
    /// (data-lf-id); the files in --assets are copied in as its assets/ folder. To change a
    /// frame, edit its saved file (printed here and by `design show`) and save that again, so
    /// its layer ids stay.
    Save {
        /// The design's id.
        design: String,
        /// The page's id. Default: the design's only page.
        #[arg(long)]
        page: Option<String>,
        /// The HTML file.
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// The frame to save into (its letter, from `design draw`). Default: a new frame.
        #[arg(long = "frame", alias = "version", value_name = "FRAME", conflicts_with = "original")]
        version: Option<String>,
        /// Save it as the page's Original (what is there now, imported or copied).
        #[arg(long)]
        original: bool,
        /// A folder of images and fonts the HTML uses as assets/…. Default: the assets folder
        /// next to the file, when there is one.
        #[arg(long, value_name = "DIR")]
        assets: Option<PathBuf>,
        /// What this frame tries, in a few words. Default: the title it was drawn with.
        #[arg(long)]
        title: Option<String>,
    },
    /// Mark a frame as being drawn again, or as failed (say why with --note).
    Mark {
        /// The design's id.
        design: String,
        /// The page's id. Default: the design's only page.
        #[arg(long)]
        page: Option<String>,
        /// The frame's letter.
        #[arg(long = "frame", alias = "version", value_name = "FRAME")]
        version: String,
        #[arg(long, value_enum)]
        state: DesignStateArg,
        /// What happened, in a sentence.
        #[arg(long)]
        note: Option<String>,
    },
    /// The layers of a frame: each element's layer id, tag, text and the layer it is in.
    Layers {
        /// The design's id.
        design: String,
        /// The page's id. Default: the design's only page.
        #[arg(long)]
        page: Option<String>,
        /// The frame's letter, or original.
        #[arg(long = "frame", alias = "version", value_name = "FRAME")]
        version: String,
    },
    /// Export a frame as one HTML file with its images and fonts inside it, or as a PNG, JPG,
    /// SVG or PDF picture of it (macOS), or (without --frame) every ready frame of the design,
    /// or of --page, as a zip of those files.
    Export {
        /// The design's id.
        design: String,
        /// The page's id. With --frame, default: the design's only page.
        #[arg(long)]
        page: Option<String>,
        /// The frame's letter, or original.
        #[arg(long = "frame", alias = "version", value_name = "FRAME")]
        version: Option<String>,
        /// Where to write it: a file for a frame (its extension may name the format), a .zip
        /// for more.
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
        /// html, png, jpg, svg or pdf. Default: what --out's extension names, else html.
        #[arg(long, value_name = "FORMAT")]
        format: Option<String>,
        /// How many pixels a PNG or JPG gives each CSS pixel: 1, 2 or 3.
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=3))]
        scale: u8,
        /// Replace a file already at --out.
        #[arg(long)]
        force: bool,
    },
    /// Import an HTML file, or a PNG, JPEG, GIF, WebP or SVG image, as a new frame of a page,
    /// marked imported. It is cleaned exactly like a saved frame; images and fonts inside it
    /// as data: addresses become files of its assets/ folder.
    Import {
        /// The design's id.
        design: String,
        /// The page's id. Default: the design's only page.
        #[arg(long)]
        page: Option<String>,
        /// The file to import.
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
    },
    /// Answer in a design comment's thread.
    Comment {
        #[command(subcommand)]
        command: DesignCommentCommand,
    },
}

#[derive(Subcommand, Debug)]
pub enum DesignCommentCommand {
    /// Reply in a comment's thread, as your bot (only from a bot's own session). Comments,
    /// resolving them and choosing a frame are the app's.
    Reply {
        /// The design's id.
        design: String,
        /// The comment's id (c1, c2…, from `design show`).
        comment: String,
        /// Your answer.
        #[arg(long)]
        text: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum DesignPageCommand {
    /// Add a page after the others.
    Add {
        /// The design's id.
        design: String,
        /// The page's name: "Confirm", "Welcome email".
        #[arg(long)]
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum DesignStateArg {
    /// Being drawn.
    Drawing,
    /// Couldn't be drawn.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ApprovalKindArg {
    /// Publishing something outside the company (a video, a post, a release).
    Publish,
    /// A new bot (filed for you by `worker create` when a bot runs it).
    Hire,
    /// Spending more than a budget allows.
    Budget,
    /// Any other call you should make.
    Decision,
}

#[derive(Subcommand, Debug)]
pub enum ApprovalCommand {
    /// Ask the user to decide something. Bots run this before publishing or any step the
    /// user must OK; it returns at once, so carry on with other work or wait for the decision.
    Request {
        #[arg(long, value_enum)]
        kind: ApprovalKindArg,
        /// What to approve, as an imperative: "Publish Episode 15 to YouTube".
        #[arg(long)]
        title: String,
        /// What it is, in a sentence or two.
        #[arg(long, default_value = "")]
        summary: String,
        /// What happens once approved, and who does it.
        #[arg(long, default_value = "")]
        on_approval: String,
        #[arg(long, default_value = "")]
        risks: String,
        /// A file to look at, relative to the company folder (repeat for more).
        #[arg(long = "file", value_name = "PATH")]
        files: Vec<String>,
        /// When it must be decided, like 2026-12-11T18:00:00Z.
        #[arg(long, value_name = "TIME")]
        decide_by: Option<String>,
        /// The channel to ask in (the app shows it among the posts). Default: the channel
        /// whose post woke this run, if one did.
        #[arg(long)]
        channel: Option<String>,
        /// A project id.
        #[arg(long)]
        project: Option<String>,
        /// A task number.
        #[arg(long)]
        task: Option<String>,
        /// Who asks (a bot id). Default: the bot this session runs as.
        #[arg(long = "from", value_name = "WORKER")]
        from: Option<String>,
    },
    /// Approvals waiting for the user (all of them with --all).
    List {
        #[arg(long)]
        all: bool,
    },
    /// One approval.
    Show { approval: String },
    /// Approve. Only you decide: from your own terminal this asks you in the Loomfox app (Needs
    /// you) and is done when you say yes there; from a bot it is refused. The command line runs as
    /// the same user as every bot and can't tell you from one.
    Approve {
        approval: String,
        #[arg(long)]
        note: Option<String>,
        /// On a folder request: let the bots waiting on it into all channel folders.
        #[arg(long, conflicts_with = "everyone")]
        all_folders: bool,
        /// On a folder request: let every bot in, now and later.
        #[arg(long)]
        everyone: bool,
        /// Refused: a command a bot asks to run is allowed in the app, where it is shown whole.
        #[arg(long)]
        code: Option<String>,
    },
    /// Send it back with what to change: asked in the app, as Approve.
    RequestChanges {
        approval: String,
        #[arg(long)]
        note: String,
    },
    /// Try again on an answer that was cut short: asked in the app, as Approve, which shows what
    /// is known of how far it got.
    Retry {
        approval: String,
        /// Kept for older scripts: the app shows what is known before you say yes.
        #[arg(long)]
        yes: bool,
    },
    /// Decline: asked in the app, as Approve.
    Decline {
        approval: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Answer the question the user asked on an approval before deciding (Ask in the app):
    /// the answer is kept with the approval, which still waits for the user, and their Needs
    /// you item shows it. Bots run this when their mail says "Answer with: loomfox approval
    /// answer N".
    Answer {
        approval: String,
        /// The answer, in a few sentences.
        text: String,
    },
    /// Put it aside until a time: asked in the app, as Approve.
    Snooze {
        approval: String,
        #[arg(long, value_name = "TIME")]
        until: Option<String>,
    },
    /// Take back folder access (the user only). With no option: "every bot", so bots hired later
    /// ask again and the bots it let in lose the grant (one you let in on its own keeps it).
    /// `--bot` takes back that bot's access to all channel folders, and with `--folder` its access
    /// to that one folder. Claude Code's trust Loomfox wrote for a folder goes when no access
    /// stands behind it; entries you made yourself are never touched.
    RevokeFolders {
        #[arg(long, value_name = "BOT")]
        bot: Option<String>,
        #[arg(long, value_name = "PATH", requires = "bot")]
        folder: Option<String>,
    },
    /// What bots may do in folders unasked: every bot, bots in all channel folders, and bots in
    /// single folders. The list `revoke-folders` takes back from.
    FolderAccess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum StatusArg {
    Todo,
    Doing,
    Review,
    Done,
    Discarded,
}

#[derive(Subcommand, Debug)]
pub enum TaskCommand {
    /// List tasks.
    List {
        /// Only this project's.
        #[arg(long)]
        project: Option<String>,
        #[arg(long, value_enum)]
        status: Option<StatusArg>,
        /// Only this bot's (an id).
        #[arg(long = "worker", alias = "fox", value_name = "WORKER")]
        fox: Option<String>,
        /// Archived tasks too.
        #[arg(long)]
        archived: bool,
    },
    /// A task: its status, branch, folder and description.
    Show {
        /// The task's number (or `old-…` for work from before tasks).
        task: String,
        /// The project; needed when more than one has this task number.
        #[arg(long)]
        project: Option<String>,
    },
    /// Create a task.
    Create {
        #[arg(long)]
        project: String,
        #[arg(long)]
        title: String,
        /// The description, in markdown.
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        /// Read the description from this file (`-` for stdin).
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
        /// Assign it to this bot (an id). Without it the task is yours; hand it over later
        /// with `task assign`.
        #[arg(long = "worker", alias = "fox", value_name = "WORKER")]
        fox: Option<String>,
        /// With --start: also start this agent on it now (a catalog id, e.g. claude), as
        /// `task start --agent` does.
        #[arg(long)]
        agent: Option<String>,
        /// Make its folder and branch now and move it to Doing.
        #[arg(long)]
        start: bool,
        /// Tasks it waits for: numbers or ids, comma separated (`--deps KTS-3,KTS-4`).
        #[arg(long, value_delimiter = ',')]
        deps: Vec<String>,
        /// The goal it is part of (a number).
        #[arg(long)]
        goal: Option<u32>,
        /// A task this one is part of (a number or id).
        #[arg(long)]
        parent: Option<String>,
    },
    /// Tasks ready to start: To do, and every task they wait for is Done (whatever its report
    /// says).
    Ready {
        #[arg(long)]
        project: Option<String>,
    },
    /// Make the task's folder and branch, and move it to Doing. With --agent, also start a
    /// session on it (a dispatch); with no bot on the task, the session is yours.
    Start {
        task: String,
        #[arg(long)]
        project: Option<String>,
        /// Start this agent on it (a catalog id, e.g. claude or codex).
        #[arg(long)]
        agent: Option<String>,
        /// The first prompt. Default: the task's title and description.
        #[arg(long)]
        prompt: Option<String>,
        /// Start it even though tasks it waits for aren't done (refused without this).
        #[arg(long)]
        anyway: bool,
    },
    /// Move the task to another status.
    Move {
        task: String,
        #[arg(long, value_enum)]
        status: StatusArg,
        #[arg(long)]
        project: Option<String>,
    },
    /// Hand the task to a bot (--worker ID), or take it back yourself (--you).
    #[command(group(clap::ArgGroup::new("to").required(true).args(["fox", "you"])))]
    Assign {
        task: String,
        #[arg(long = "worker", alias = "fox", value_name = "WORKER")]
        fox: Option<String>,
        /// The task is yours again.
        #[arg(long)]
        you: bool,
        #[arg(long)]
        project: Option<String>,
    },
    /// Mark the task blocked: what it waits on (you, a bot's id or another task) and why.
    Block {
        task: String,
        /// `you`, a bot's id, or a task's id such as KTS-3.
        #[arg(long, default_value = "you")]
        by: String,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Make the task a sub-task of another (--to, a number or id), or of nothing (--none):
    /// the task itself stays either way.
    #[command(group(clap::ArgGroup::new("of").required(true).args(["to", "none"])))]
    Parent {
        task: String,
        #[arg(long)]
        to: Option<String>,
        /// Unlink it from its parent.
        #[arg(long)]
        none: bool,
        #[arg(long)]
        project: Option<String>,
    },
    /// Put the task's sub-tasks in this order (numbers or ids, comma separated); any not named
    /// follow by number.
    Order {
        task: String,
        #[arg(long, value_delimiter = ',', required = true)]
        subtasks: Vec<String>,
        #[arg(long)]
        project: Option<String>,
    },
    /// The task no longer waits on anything.
    Unblock {
        task: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Say TEXT in the task's chat, as the bot this session runs as (as Loomfox's session host
    /// tells it), else as you: how a bot answers what the user wrote in the task's chat. It
    /// never moves the task.
    Say {
        task: String,
        text: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Change the task's title or description, as the bot this session runs as (as Loomfox's
    /// session host tells it), else as you. Everything else about the task stays, and it never
    /// moves the task.
    Edit {
        task: String,
        #[arg(long)]
        project: Option<String>,
        /// The new title.
        #[arg(long)]
        title: Option<String>,
        /// The new description, in markdown (replaces the old one).
        #[arg(long, conflicts_with = "body_file", allow_hyphen_values = true)]
        body: Option<String>,
        /// Read the new description from this file (`-` for stdin).
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
        /// Add this markdown to the end of the description.
        #[arg(long, allow_hyphen_values = true)]
        append: Option<String>,
    },
    /// The task's changes against its base, as a unified diff.
    Diff {
        task: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Merge the task's branch into its base, then remove its folder and branch.
    Merge {
        task: String,
        /// Commit uncommitted changes first, with the task's title as the message.
        #[arg(long)]
        commit_all: bool,
        #[arg(long)]
        project: Option<String>,
    },
    /// The task's pull request on GitHub: opens it (pushes the branch, then `gh pr create`
    /// with the task's title and description) when it has none, else shows its state and
    /// checks, and marks the task Done once it merged. Uses your own `gh` and its sign-in.
    Pr {
        task: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Drop the task: its folder and branch are deleted (`git branch -d`).
    Discard {
        task: String,
        /// Even with uncommitted changes, or commits its base doesn't have (`git branch -D`).
        #[arg(long)]
        force: bool,
        #[arg(long)]
        project: Option<String>,
    },
    /// Put the task away: its folder is removed, its branch kept, and it leaves the board.
    Archive {
        task: String,
        /// Even with uncommitted changes (they are lost).
        #[arg(long)]
        force: bool,
        #[arg(long)]
        project: Option<String>,
    },
    /// Bring an archived task back, its folder made again from its branch.
    Unarchive {
        task: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Delete the task, from any status: its record, chat and folder go to the Trash, its
    /// branch is kept as `trash/<id>` unless fully merged, its sessions are unlinked, and tasks
    /// waiting for it stop waiting. Refused while a session runs on it.
    Delete {
        task: String,
        /// Keep its sub-tasks, as top-level tasks; without it they are deleted too.
        #[arg(long)]
        keep_subtasks: bool,
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum UntilArg {
    /// The agent finished its turn (its hooks say ready or idle; without hooks, no output for
    /// a few seconds).
    Idle,
    /// The agent is waiting on a person.
    NeedsYou,
    /// The program ended.
    Exit,
}

#[derive(Subcommand, Debug)]
pub enum AgentCommand {
    /// Agents found on this Mac.
    Installed,
    /// Start an agent in a task's folder (or a project's) as a session the app shows as a tab.
    Launch {
        /// The task to work on; its folder is made if it has none yet.
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        project: String,
        /// A catalog id. Default: the task's agent, else the bot's own, else claude.
        #[arg(long)]
        agent: Option<String>,
        /// Run as this bot (an id). Default: the task's bot.
        #[arg(long = "worker", alias = "fox", value_name = "WORKER")]
        fox: Option<String>,
        /// The first prompt. Default for a task: its title and description.
        #[arg(long)]
        prompt: Option<String>,
    },
    /// Sessions in the session host.
    List,
    /// The session's screen as text. For people and debugging: agents don't coordinate by
    /// reading another session's screen; reports and questions come by mail.
    Read {
        session: u64,
        /// Only the last N lines.
        #[arg(long)]
        lines: Option<usize>,
        /// Keep printing new lines until the program ends.
        #[arg(long)]
        follow: bool,
    },
    /// Type text into the session.
    Send {
        session: u64,
        text: String,
        /// Press Enter after the text.
        #[arg(long)]
        enter: bool,
    },
    /// Press keys in the session: ctrl-c, esc, enter, tab, up, down, left, right, backspace, …
    Keys {
        session: u64,
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Wait until the session is idle, needs you, or exits. For people and debugging: agents
    /// don't wait on each other; `done` reports and `ask` questions arrive as messages.
    Wait {
        session: u64,
        #[arg(long, value_enum)]
        until: UntilArg,
        /// Give up after this many seconds (exit code 2).
        #[arg(long, default_value_t = 600)]
        timeout: u64,
    },
    /// End the session's program.
    Kill { session: u64 },
}

#[derive(Subcommand, Debug)]
pub enum DevinCommand {
    /// Saves a Devin API key (a service user's key or a personal access token, cog_…), read
    /// from a pipe (never a terminal, which would show it), after checking it with Devin. It is
    /// kept in the Keychain; DEVIN_API_KEY in the environment wins over it.
    Login,
    /// Forgets the saved Devin API key.
    Logout,
    /// Which Devin API key is in use, and its organization.
    Status,
    /// Starts a Devin cloud session on PROMPT and follows it: what Devin says, its pull requests
    /// and its state go to the tab and the session record. A line typed here is sent to Devin.
    /// When Devin finishes a task's run, its last message is the run's report. The Devin cloud
    /// bot runs this.
    Run {
        /// What Devin should do; asked for when left out.
        prompt: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum SkillsCommand {
    /// Install (or update) the Loomfox skills, loomfox-cli and loomfox-orchestration, for agents:
    /// ~/.claude/skills/{loomfox-cli,loomfox-orchestration} for Claude Code,
    /// ~/.agents/skills/{loomfox-cli,loomfox-orchestration} for Codex and other agents, and Cursor's, Droid's, Grok's
    /// and Kiro's own folders. Without --agent, for each agent found on the PATH (Claude Code
    /// when none is). An edited copy is left alone unless --force.
    Install {
        /// claude, codex, cursor, droid, grok, kiro or all.
        #[arg(long)]
        agent: Option<String>,
        /// Also replace a copy that was edited (its changes are lost).
        #[arg(long)]
        force: bool,
    },
    /// Where the skill is installed, and whether it is this version.
    Status,
}

#[derive(Subcommand, Debug)]
pub enum SetupCommand {
    /// Link ~/.local/bin/loomfox (LOOMFOX_BIN_DIR) to this command, or to --target. Repairs a
    /// stale link; never replaces a file that isn't a link.
    Cli {
        #[arg(long)]
        target: Option<std::path::PathBuf>,
    },
    /// Whether the command is linked, on the login shell's PATH, and the skills installed.
    Status,
}

#[derive(Subcommand, Debug)]
pub enum ChannelCommand {
    /// Every channel, with what it's for.
    List,
    /// A channel's latest posts, threads under the post they answer.
    Read {
        name: String,
        /// Only the last N posts.
        #[arg(long, default_value_t = 40)]
        last: usize,
    },
    /// Post to a channel. Use the thread id from the message that called you to answer in its
    /// thread.
    Post {
        name: String,
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        /// Read the post from this file (`-` for stdin).
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
        /// The post this answers (its id).
        #[arg(long)]
        thread: Option<String>,
        /// Ask the user a question: an answer they can pick with one click (repeat for each,
        /// at most 4). The post then calls them, whether or not it @-mentions them.
        #[arg(long = "choice", value_name = "ANSWER")]
        choices: Vec<String>,
    },
    /// Allow the bots a Loomfox note asks your OK for to work in the company's channel folders,
    /// and wake them for the post they were called for. Only you can allow this, in the Loomfox
    /// app (or with `loomfox approval approve N` from your own terminal, which asks you there):
    /// this command is refused.
    Allow {
        name: String,
        /// The note's id (it says "… need your OK to work in #name's folder").
        note: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum DmCommand {
    /// Send your reply to the user's direct message (only from the run their message started).
    Reply {
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        /// Read the reply from this file (`-` for stdin).
        #[arg(long, value_name = "FILE")]
        body_file: Option<PathBuf>,
        /// The message it answers, as the command you were given names it. Without it, what the
        /// reply asks for may only be offered to the user.
        #[arg(long, value_name = "MESSAGE")]
        answers: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum GoalCommand {
    /// Goals, open first.
    List,
    /// Add a goal.
    Create {
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        body: String,
    },
    /// Mark a goal done (or open again with --reopen).
    Done {
        goal: u32,
        #[arg(long)]
        reopen: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum DispatchCommand {
    /// Dispatches, with whether each is running and its waiting mail.
    List {
        /// Only running ones.
        #[arg(long)]
        live: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `loomfox …` lines in a skill's fenced code blocks, with `\` continuations joined and
    /// trailing `# …` comments dropped.
    fn commands(skill: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut fenced = false;
        let mut line = String::new();
        for raw in skill.lines() {
            let trimmed = raw.trim();
            if trimmed.starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if !fenced {
                continue;
            }
            line.push_str(trimmed.trim_end_matches('\\').trim_end());
            if trimmed.ends_with('\\') {
                line.push(' ');
                continue;
            }
            let command = std::mem::take(&mut line);
            let command = match command.find("  #") {
                Some(at) => command[..at].trim().to_string(),
                None => command.trim().to_string(),
            };
            if command.starts_with("loomfox ") {
                out.push(command);
            }
        }
        out
    }

    /// Splits a command line as a shell would: words, with "…" and '…' quoting.
    fn words(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut word = String::new();
        let mut quote: Option<char> = None;
        let mut any = false;
        for ch in line.chars() {
            match (quote, ch) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), c) => word.push(c),
                (None, '"' | '\'') => {
                    quote = Some(ch);
                    any = true;
                },
                (None, c) if c.is_whitespace() => {
                    if any || !word.is_empty() {
                        out.push(std::mem::take(&mut word));
                    }
                    any = false;
                },
                (None, c) => word.push(c),
            }
        }
        if any || !word.is_empty() {
            out.push(word);
        }
        out
    }

    #[test]
    fn every_command_the_skills_show_parses() {
        for loomfox_core::agent_skill::Skill { name, source: skill, .. } in loomfox_core::agent_skill::SKILLS {
            let lines = commands(skill);
            assert!(lines.len() >= 8, "{name}: only {} commands found", lines.len());
            for line in lines {
                if let Err(error) = Cli::try_parse_from(words(&line)) {
                    panic!("{name}: `{line}` doesn't parse:\n{error}");
                }
            }
        }
    }

    #[test]
    fn the_splitter_reads_quotes_and_continuations() {
        assert_eq!(words(r#"loomfox send --to dispatch:7 --body "Also, cancellations.""#), ["loomfox", "send", "--to", "dispatch:7", "--body", "Also, cancellations."]);
        let skill = "```sh\nloomfox task create --title \"A\" \\\n  --worker ren   # hand it over\necho no\n```\nloomfox outside\n";
        assert_eq!(commands(skill), ["loomfox task create --title \"A\" --worker ren"]);
        // The check has teeth: a command or option the CLI doesn't have fails.
        assert!(Cli::try_parse_from(words("loomfox agent spawn --project website --task 5")).is_err());
        assert!(Cli::try_parse_from(words("loomfox task create --title A --dependencies 3")).is_err());
    }
}
