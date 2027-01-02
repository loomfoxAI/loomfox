# Changelog

What changed in each Loomfox release. Every release's full list of commits, downloads and checksums is on its [GitHub release page](https://github.com/loomfoxAI/loomfox/releases).

## [0.1.8](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.8) · 2027-01-01

**Designs, more to Always allow, and agent commands in chat**

Designs is a new place to ask your bots for a screen, see every version they draw on one canvas, and pick the one to build. Always allow now covers a bot's connectors and its agent's own tools as well as its commands, a bot's agent commands such as `/mcp`, `/login` and `/plugin` run from its chat, and what you decide from your own terminal is confirmed in the app. Loomfox also no longer redraws the window over and over while nothing changes.

#### New

- 🎨 **Designs:** a new page in Companies mode. Ask a bot to draw a screen and each try becomes a version on one canvas. Select a layer to ask about it or edit it by hand, draw with the Frame, Text and Draw tools, leave comments the bot answers, compare two versions side by side, and press Use on the one you want to make its build task. A design also opens as a tab in Code mode.
- 📤 **Export and import designs:** save a version as PNG, JPG, SVG, PDF or HTML, several as a zip, or copy one as an image. Import an HTML file or a picture as a new version. Pictures and PDF export on the Mac; Windows and Linux export HTML.
- ✅ **More to Always allow:** besides its commands, a bot's calls to its connectors and its agent's own tools (edits, web fetch and others) can be always allowed for that bot, right on the chat card. A command card can also always allow `gh` or `loomfox` for every bot, for everyday commands in the bot's own folder; merges, checkouts, edits, deletes and the like still ask. Settings › Access lists every rule with Remove.
- ⌨️ **Agent commands in chat:** type `/mcp`, `/login`, `/model`, `/plugin`, `/agents`, `/skills` or another command of the bot's agent in its DM, and its terminal opens over the chat so you can answer what the command shows. A Sign in button does the same when a connector needs a sign-in.
- 🔁 **Try again:** when a bot can't start on your message, the reason stays in the chat with Try again, in DMs and channels.
- 🗂️ **Drag tasks between columns** on the board. A card slides to its new column whenever its task changes status, by you or a bot.
- 🧾 **Tasks made from an answer** show as a live card under that answer.
- 🖥️ **Your terminal, confirmed in the app:** approvals and other decisions you make with the `loomfox` command from your own terminal wait in Needs you for your yes. A task moved from the command line shows in Needs you as "Was this you?", and what you post from there reads "You, from Terminal". So a bot can't decide or post as you.
- 🦊 **Bot card in Code mode:** Bot profile opens a card with the bot's purpose and skills, and See full profile opens its page in a sheet without leaving Code mode.
- 📱 **Phone helper:** setup and Settings › Computers & phones can install a small background helper, so the Loomfox phone apps (coming soon) can reach this computer at home or over Tailscale. Over Tailscale, only your own devices get in.

#### Fixes

- **Speed:** the window no longer redraws over and over while nothing on it changes, and Code mode keeps its terminal, file, diff, Browser and Mobile tabs ready instead of drawing them again.
- **Working status:** Home shows Working only while a task's session runs; a Doing task with nothing running reads "doing" in grey. The Tasks list drops its Cost column so titles have room.
- **Who did what:** hires, folder access, approvals, mail, task chat and activity count as a bot's or yours only from Loomfox's own records, so bots can't post or decide as you.
- **Layout:** headers stay clear of the window buttons, headers, composers and panels share one edge, Home, Bots, Needs you and Connectors have quieter controls, and setup's wording is plainer.

## [0.1.7](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.7) · 2026-12-26

**Chats that show the work, MCP servers, and safer merges**

Bots now show their steps, questions and every line they change right in the chat, MCP servers live in Code mode and Settings, and approving a task merges exactly the commit you reviewed. Many fixes make tasks, approvals and mail safe when two changes land at once.

#### New

- 🧾 **See what a bot changed:** a chat shows each edit's lines as the bot makes them, and keeps them after it answers. A direct message shows the bot's steps and the questions it asks.
- 🔌 **MCP servers:** see and manage them in Code mode and in Settings › Connectors, with a Plugins view behind the title switch.
- ✅ **Merge exactly what you reviewed:** approving a task lands the very commit you looked at on main, per project, and the merge form shows every line it binds.
- 💬 **Send while a bot answers**, in every chat. Your draft is never overwritten by new mail.
- 🗂️ **Task side panels:** the Tasks page opens the picked task in a side panel, like Workflows. A task touched in a DM or channel opens beside it, and a click opens the full task page.
- 🧵 **Task channels:** make a channel from a task, archive it when the task is done, and delete it from Archived.
- 📚 **Skills library:** every skill on this computer in one place, including the skills.sh library, with copies matched by their files.
- 🦊 **Hire dialog** sizes to the window, wraps long lines and animates.
- 🏢 **Org chart** shows bots only, and each card names the computer the bot works on. Workflows have their own page.
- ☁️ **Loomfox Cloud sign-in** from Settings, in early access.

#### Fixes

- **Tasks and approvals:** no change, answer, edit or reply is lost when two are made at once, and an approval you half-answered picks up where it stopped.
- **Sessions:** a merged task's session rows stay Done (not "Failed: exit 129") and survive a restart until you close them. A stopped session is over before it leaves the list.
- **Chats:** opening a chat onto unread messages no longer crashes, a DM no longer sticks on Thinking, and a hook's bare name is never shown as what a bot is doing.
- **Modes:** nothing inside the app switches between Companies and Code; only the top bar does, and menu items work where you are or are greyed out.
- **Git:** pushes pass the credential helpers git would use for github.com, and empty certificate settings are no longer passed to git.
- **Windows and Linux:** Claude Code's trust of a folder is found however Windows spells the path, a reviewed tree keeps file modes and line endings as git does, and the workspace builds without warnings.

## [0.1.6](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.6) · 2026-12-20

**Bots on local models with Ollama, and Always allow**

A bot on Claude Code or Codex can now run on a model on your own machine through Ollama, keeping its memory, skills and connectors. You can also always allow one exact command for a bot, and the hire and task pages are quicker to use.

#### New

- 🦙 **Run a bot on Ollama:** on a Claude Code or Codex bot's page, set Runs on to Ollama and type a model, such as `qwen3-coder`. Its memory, skills and connectors stay the same, and nothing it does goes to Anthropic or OpenAI. Ollama's address is set in Settings and defaults to this computer. Set Ollama's context length to 64k or more first, or the agent loses track of long tasks. Models whose names end in `:cloud` run on Ollama's cloud.
- ✅ **Always allow:** when a bot asks to run a command, you can allow that exact command for that bot from now on. Read-only programs can be allowed in one folder, and the rules go when you fire the bot.
- 🧾 **Clearer approvals:** each command request is its own item in Needs you, with plain wording, and answered requests stay readable.
- 🦊 **Hire in two steps** that fit the window, opening over the page you're on. Esc goes back to where you were.
- ✋ **Stop at once:** Stop, or Esc in a chat, stops the bot that's working right away.
- 📝 **Task drafts per task:** what you type in a task's box stays with that task, and a task page opens with its box ready to type in.

#### Fixes

- **Task chat:** a message on a To do task never starts it by itself; Start does, and it starts only the task you saw.
- **DMs:** a held message reruns only as you sent it, the answer is always that bot's own, and DM runs now count toward spend.
- **Working status:** a turn typed in by mail shows Working, as its chat does.

## [0.1.5](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.5) · 2026-12-19

**Bots take on work from chat, and ask before they run a command**

Ask a bot for something in a DM or a channel and it does the work, or makes the tasks for it. When a bot needs a permission, a sign-in or a folder, the request now waits for you in Needs you. And the window no longer freezes while Loomfox reads from disk.

#### New

- 💬 **Work from chat:** every bot can do work you ask for in a DM or a channel. The company's lead splits it into tasks, and any bot makes a task when you ask for one. Ask to hire, fire or change the lead and the right form opens for you to confirm.
- 🔐 **Allow once or Deny:** when a bot running on Claude Code asks permission to run something, the request shows in Needs you with the whole command. With no answer in 9 minutes, the bot is told no.
- 🔑 **Sign-in and folder problems in Needs you:** a failed git sign-in or certificate, or a Mac folder macOS keeps Loomfox out of, becomes an item with the buttons to sort it out.
- 👋 **Fire a bot:** pick who takes over its tasks, workflow steps and reports. Undo is there for 10 seconds, and the bot's folder goes to the Trash.
- ⭐ **Choose who leads:** Make lead is on the bot's page and in the org chart.
- 🩺 **Access checkup:** Settings › Access lists what your bots need, from folders and git to agents, GitHub and notifications, with a button for each problem.
- ✨ **Livelier chats:** a clear progress line while a bot works, and replies that arrive smoothly in its place.
- 🌐 **Take over a Browser tab:** while you drive, the bot's site rules don't stop you, so you can sign in through another site. Open in your browser is there for sites that refuse built-in browsers.
- 🗑️ **Delete a task:** in any task's ⋯ menu, whatever its status, or in bulk on the Tasks page. Undo is there for 10 seconds; after that it stays in the Trash. Its branch is never deleted.
- 🔁 **Delete a workflow** from its page or its row in the list. A one-off request stays a task, and a drafted workflow can become a task instead.

#### Fixes

- **Speed:** the window stays responsive during reloads. Switching globes and ⌘K open at once.
- **Sending messages:** what you send in a channel, DM or task shows at once, and you can send the next one straight away.
- **Task chat:** steps keep showing as running while the bot's program runs, instead of "Didn't finish", and each row says what the bot did.
- **Signing in on a bot's Browser tab (Mac):** checks built into a page, such as a captcha, now load. A bot's site rules decide which pages it opens, not what those pages embed.
- **Text fields:** large text, like your name in onboarding, no longer has the bottoms of letters such as g and y cut off.
- **Needs you:** a quick second press no longer decides a request you haven't seen, and Allow on a folder can't be sent twice.
- **Review changes:** it says when the diff is loading or couldn't be read, instead of "No changes".
- **Hire:** Name, Role and Reports to come first, so they're no longer pushed out of sight.
- **Channels:** the "Nobody answers" option is gone. Every bot now gets a post with no @-mention in channels that used it.

## [0.1.4](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.4) · 2026-12-18

**Notifications, a new Needs you, and chats that show the bots' work**

Loomfox 0.1.4 tells you when a bot needs you, puts every decision on one Needs you page, and shows what a bot did while it worked: its thinking, commands, plan and sources, in channels, DMs and task chat.

#### New

- **Notifications:** a bell in the top bar, toasts and macOS banners, a sound per type, quiet hours, and settings per company and per task.
- **Needs you, rebuilt:** two groups with a preview pane, a full approval page, and a Reply page for a bot's question. A folder request names every bot waiting on it.
- **Chats that show the work:** a bot's turns show its thinking, commands, plan, sources and test results. Messages are Markdown with clickable mentions, task ids and links. DMs add Copy, Good, Bad and Retry. Attach files and pictures, or dictate with the mic.
- **Channels:** a post with no @-mention goes to every bot. Your post shows as it sends, with Retry if it fails. Bots answer inline under each post, and thread replies stay in their thread.
- **Task page:** the brief on top and the chat below, sub-tasks, Approve and Request changes, and a resizable panel. The Tasks page gets a board, a list, lanes by bot, filters and bulk actions.
- **Code mode, redesigned:** the sidebar lists your open agent sessions. A right panel holds Source control, Checks and Agents. Review changes opens the diff in place. New worktree and Clone from GitHub are rebuilt.
- **Pick the agent, model and effort** for a DM. Gemini, Cursor and Grok can answer DMs too.
- **Org chart and workflows:** live status on the chart, drag a bot to change who it reports to (with Undo), and a run board for workflows.
- **Loomfox opens where you left it:** the same mode, company, page and Code row.
- **Korean:** Code mode and Companies mode speak Korean. Loomfox follows your Mac's language, or pick one in Settings › General › Language.

#### Fixes

- **Status:** "Working" no longer sticks after an agent stops. A task's status comes from its live sessions.
- **Restarts:** a session cut off by a restart or update resumes where it was, and gets the messages that waited for it.
- **Chat order:** task messages sit in the thread at their time, not under your newest message.
- **Home feed:** Return sends an answer, and the answered row stays with "Sent" instead of vanishing.
- **Korean input:** Return finishes the syllable instead of sending early.
- **Windows:** DM files and pictures and read-only notes runs work on drive paths, the `loomfox` command no longer runs out of stack, and a clone from a local folder is named for its repo.
- **Fonts:** the interface no longer uses a monospace font; only terminals, the file viewer and diffs do.

## [0.1.3](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.3) · 2026-12-12

**Hover that answers at once, Code cards with their names, and Devin CLI**

Fixes for 0.1.2: menus and rows now light up the moment you hover them, and every card under Projects in Code shows its name again. The Devin CLI also joins the agent catalog.

#### New

- 🤖 **Devin CLI in the agent catalog:** pick Devin from the + menu and Agent settings, with its install line, its mark and its skills folder, like the other agents.

#### Fixes

- **Speed:** hovering a menu or row redraws at once. Every redraw used to list every font on your computer many times over; now the code font is found once. In a test with the globe menu open, drawing time fell from about 1.2 s to 42 ms.
- **Code:** each card under Projects shows its name again: `main` beside `primary`, and each task's title, instead of an ellipsis.

## [0.1.2](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.2) · 2026-12-12

**Company mode, finished, and agents that never make you wait**

Company mode is ready to run a company: bots ask you with answer buttons, tasks show live steps and their diffs, workflows run monthly and can be stopped, and budgets can ask before spending more. Under it, every agent's output now gets its own lane, so typing stays instant even with eight agents dumping build logs.

#### New

- 🛣️ **Lanes for agent output:** each agent's terminal is read and drawn on its own threads, and a flood takes turns on about four cores. With eight agents each printing 32 MB as fast as they can, what you type into a ninth shell shows in about 1 ms, and the shell you're typing into always goes first.
- 💬 **Bots ask you, with buttons:** a bot's question in a channel shows its answers as buttons and also lands in Needs you; answering in either place clears both. Task cards show what a running task is doing, with Stop, and a finished one's changed files, with Diff.
- 📋 **Live task page:** a running task shows how long it has run, its last steps and what it last said; Activity lists each changed file with lines added and removed; Approver and Limit come from the bot's settings; one status badge everywhere.
- 🏢 **New company, reviewed:** a Review step before Create, and your CEO (Reed by default) can be renamed and given another portrait.
- 💰 **Budgets that ask first:** When it runs out can Pause, Ask me first or Keep going. Ask me first puts the bot in Needs you with Allow once, and Raise always clears what was spent.
- 🔁 **Workflows:** a Monthly schedule, a Stop button for a running workflow, live step state on the chart, every past run, a real Then menu, and New workflow from the org chart.
- 🧠 **Bot profile and memory:** rules switch back on, memory notes edit in place and move between the bot and the company, and connectors can be set to Ask first.
- ⌨️ **/ for your skills:** type / in a channel, thread or direct message to run one of your skills; its answer stays in your notes.
- 🔀 **Pull requests from tasks:** open a task's pull request from its header and see its state and checks (`loomfox task pr`, through your own gh).
- 🌐 **Bots in the browser:** a bot's Browser tab, site rules with Always on this site, and saved sign-ins that bots can use without seeing the password (Mac only for now: they live in the Keychain).
- 🤖 **Devin as an agent:** the Devin CLI as a built-in agent, and Devin cloud sessions for tasks.
- 📚 **Skill library and bot templates:** skills from folders and git repositories with updates, and bot templates and preset skills from loomfoxAI/bots.
- 🌍 **Globes:** rename a globe or move it to the Trash, and keep the command line to one globe with `LOOMFOX_GLOBE`.

#### Fixes

- **Safety:** answers Loomfox types into an agent's terminal can no longer end the paste and run as keys; pushes and fetches keep your own credential helpers, never a repository's.
- **Windows and Linux:** the app builds again (it hadn't since the Browser tab), a git skill added from a Windows path gets its name, and the globe Trash works on Windows.
- **Status that agrees:** a task's badge, banner and live card show one state; the sidebar counts only bots that are really working; a stopped workflow's later steps say Not reached.
- **Smaller fixes:** Needs you rows show the message, not its heading; a task card shows once per channel; section captions are gone across the app.

## [0.1.1](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.1) · 2026-12-10

**The first Loomfox release for Windows and Linux, alongside the Mac.**

- Windows and Linux builds.
- Agent rows show each agent's logo, with live status for agents started from a shell.
- The pane header shows which agent is at work.
- Worktree setup copies your project's ignored files (such as `.env`) into new worktrees, after you approve it. This is Mac and Linux only for now.
- Small motion throughout the app.
- The bundled skills' descriptions are quoted, so `npx skills add loomfoxAI/skills` reads them.

## [0.1.0](https://github.com/loomfoxAI/loomfox/releases/tag/v0.1.0) · 2026-12-10

**The first public release, for the Mac.**
