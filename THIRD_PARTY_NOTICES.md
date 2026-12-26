# Third-party notices

## Orca

Some of Loomfox's behaviour follows Orca (https://github.com/stablyai/orca), read at commit
`eafe2491`. Loomfox's code is written anew in Rust; the parts below follow Orca's logic closely
enough that we credit them here.

| Loomfox | Follows Orca's |
|---|---|
| `app/src/file_drop.rs`: what a terminal gets when files are dropped on it (shell quoting, raw image paths, separators) | `terminal-drop-path-writer.ts`, `image-path-paste.ts`, `shell-path-quoting.ts` |
| `app/src/panes.rs`: drop zones for splitting a pane (the outer fifth of each edge) | tab-group drop zones |
| `app/src/pan_zoom.rs`: image pan and zoom (fit scale, zoom limits relative to the fit, zoom about the cursor, wheel pinch factor, byte sizes) | `src/shared/document-preview/pan-zoom-view.ts`, `src/renderer/src/components/editor/viewer-viewport/image-viewer-zoom.ts`, `use-pan-zoom-wheel.ts` |
| `app/src/commands.rs`: quick commands kept per project, run in a new titled terminal tab | quick commands |
| `app/src/shell/pages/onboarding.rs`: the first-run flow (one step at a time with progress marks, "Set up later", Escape asking "Skip setup?" / "No, keep going", ⌘↵ to continue, finishing once), and marking people who used the app before setup existed as set up; the flow's "Add your first project" step |  `src/renderer/src/components/onboarding/` (`OnboardingFlow`, `OnboardingFooter`, `OnboardingSkipConfirmationDialog`, `should-show-onboarding.ts`), `onboarding-normalization.ts` |
| `crates/loomfox-core/src/setup.rs`: linking the CLI from the bundle (refusing anything that isn't its own link), and reading the login shell's PATH between markers with a timeout | `src/main/cli/installation/cli-command-installation.ts`, `src/main/startup/shell-environment/hydrate-shell-path.ts` |
| `crates/loomfox-core/src/agent_skill.rs`: which skills folder each agent reads, and replacing only copies Loomfox wrote (by hash) | `src/shared/skills/installation/skill-install-providers.ts`, `src/shared/skills/bundled/bundled-skill-plan.ts` |
| `crates/loomfox-agents/src/catalog.rs` (`docs_url`): each agent's install docs | `homepageUrl` in `src/renderer/src/lib/agent-catalog/` |
| `app/src/shell/organisms/tasks.rs` (New project): one dialog with New repository / Clone / Existing folder / Plain folder, and asking about the repository's own hooks when it is added rather than later | `src/renderer/src/components/sidebar/project-admission/` (`create`, `clone-folder`, `dialog`), `src/renderer/src/components/agent-workspace-trust/` |
| `app/src/shell/organisms/projects.rs`: hidden projects listed at the end of the sidebar with Show, and dropping projects whose folder went away | `src/renderer/src/components/sidebar/hidden-projects/` |
| `crates/loomfox-core/src/hire.rs` (`one_shot_args`): asking Claude Code or Codex for text with no tools, hooks or MCP servers (`claude -p --tools "" --permission-mode dontAsk --strict-mcp-config`, `codex exec --ephemeral --skip-git-repo-check -s read-only`), the prompt on stdin | `src/shared/source-control/ai/generation/commit-message-agent-specs-primary.ts`, `src/shared/text-generation/launch/claude-background-run-isolation.ts` |
| `app/src/shell/organisms/setup_guide.rs` (Code): "Add a project to get started" in the main area of a company with no projects, with an existing folder as the first choice; landing in the project right after it is added; the setup card's progress read from what exists, and Hide remembered | `src/renderer/src/components/onboarding/landing/Landing.tsx`, `project-admission/dialog/AddRepoStartSteps.tsx`, `project-admission/completion/`, `src/renderer/src/components/setup-guide/` |
| `app/src/plan_usage.rs`: reading each agent's plan usage — Claude Code's sign-in (its Keychain item, named with a hash of CLAUDE_CONFIG_DIR, else `.credentials.json`), the `/api/oauth/usage` windows and per-model limits, the plan from the stored subscription and tier; Codex's read-only `app-server` probe (`account/rateLimits/read`) with the backend usage reply as fallback, window classification by duration, reset times, and honouring retry-after | `src/main/rate-limits/providers/claude/` (`claude-oauth-credentials.ts`, `claude-oauth-usage-request.ts`, `claude-usage-window.ts`), `src/main/claude-accounts/runtime-auth/keychain.ts`, `src/main/rate-limits/providers/codex/` (`codex-rpc-rate-limit-probe.ts`, `codex-rate-limit-window-classification.ts`, `codex-backend-usage-client.ts`), `src/main/rate-limits/providers/usage-retry-after.ts` |
| `app/src/shell/organisms/plans.rs`: the status bar's Plans segment and its usage popover (Detailed and Compact rows, sort by Used, per-agent detail) | `src/renderer/src/components/status-bar/usage/` |
| `app/src/shell/organisms/projects.rs`, `app/src/shell/organisms/tasks.rs` (project header, menu and groups): the project header's fold, ⋯ menu and New task shown on hover; the menu (Project settings, Change project icon, Hide worktrees made outside Loomfox, New group from project, Move to group, Hide from sidebar, Remove project); project groups named after their first project, renamed inline, folded, and dropped when left empty; the main checkout row with its Detached HEAD chip | `sidebar/worktree-list/rows/RepoHeaderProjectActionsMenuContent.tsx`, `ProjectHeaderActions.tsx`, `repo-header-project-actions.tsx`, `ProjectGroupHeaderMenuContent.tsx`, `project-group-header-actions.tsx`, `use-project-group-dialogs.ts` |
| `app/src/shell/pages/settings_page.rs`, `crates/loomfox-core/src/project.rs` (`set_editor`), `crates/loomfox-core/src/git.rs` (`untrust`): Settings as a full page, with a sidebar (Back to app, Search settings ⌘F, the setup checklist with its progress ring, Loomfox's pages, then each project with its tile); a project's page with Identity (display name, icon with Reset, a colour from auto, seven swatches or a custom one, and Letters / Avatar / Icon / Emoji tabs with letters suggested from the name), Agent folder trust (Trust repository / Let agents ask), Open in, Location (Reveal in Finder, Copy path) and Remove project | `settings/navigation/SettingsSidebar.tsx`, `SettingsSidebarSearch.tsx`, `settings-project-list.ts`, `settings/repository/RepositoryPane.tsx`, `RepositoryAgentTrustSection.tsx`, `identity/RepositoryIconTabs.tsx`, `RepositoryIconColorSection.tsx`, `RepositoryIconEmojiPicker.tsx` |
| `app/src/shell/organisms/new_worktree.rs`, `crates/loomfox-core/src/task.rs` (`NewTask` base, branch and sparse), `crates/loomfox-core/src/git.rs` (`local_branches`, `set_sparse`): the New worktree composer behind the project header's "+" (tooltip "Create new worktree for {project}"): Project, a Name with a random suggestion and its branch `{owner}/{name}`, Create from a branch, Assign to (you or a worker), Agent (or a blank terminal), a note or task, Advanced with Sparse checkout, and a footer with Create more and ⌘↵ | `new-workspace/composer/NewWorkspaceComposerModal.tsx`, `NewWorkspaceComposerCard.tsx`, `NewWorkspaceComposerProjectSection.tsx`, `NewWorkspaceComposerNameSection.tsx`, `NewWorkspaceComposerAgentSection.tsx`, `NewWorkspaceComposerAdvancedSection.tsx`, `NewWorkspaceComposerFooter.tsx`, `sidebar/worktree-list/rows/repo-header-create-state.ts` |
| `crates/loomfox-core/src/cleanup.rs`, `crates/loomfox-cli/src/cleanup.rs`, `app/src/shell/organisms/storage.rs`: clearing worktrees by rule (each candidate checked again just before removal, with anything unknown kept), the protections (a live terminal, uncommitted changes, unpushed commits, locked worktrees, the main checkout), last activity from commits and edits, moving ignored files to the Trash before removal while skipping rebuilt folders, measuring Claude Code and Codex history, and the cleanup activity log | `src/shared/workspace-cleanup/` (`workspace-cleanup-policy.ts`, `workspace-last-active.ts`, `codex-history-disk-usage.ts`, `workspace-cleanup-groups.ts`), `src/main/ipc/workspace-cleanup/`, `src/cli/workspaces/workspace-cleanup.ts` |
| `crates/loomfox-core/src/mail.rs`, `crates/loomfox-core/src/orchestrate.rs`, `crates/loomfox-core/src/dispatch.rs`, `crates/loomfox-cli/src/orchestrate.rs`: orchestration by mail — handles for a running session and for groups, `send`/`ask`/`reply`/`done` with a reply id, messages delivered at the end of the receiver's turn instead of polled for, the message banner ("From: X (type)", Subject, the reply line), a done report moving the task to review, and tasks with dependencies where a done dependency unblocks whatever its report says (`task ready`) | `skills/orchestration/SKILL.md`, `src/main/runtime/orchestration/mailbox/` (`formatting/message-formatting.ts`), `src/main/runtime/orchestration/turn-delivery/`, `src/shared/orchestration/` |
| `crates/loomfox-term/src/program_status.rs`: reading the Program Status Protocol (OSC 7501) from a PTY stream: the query reply, the report grammar and its limits (keys, ids, base64 text, progress), carrying split sequences between chunks, the terminators (BEL, ST, CAN/SUB), and the root record's lifetime (OSC 133 A ends the program but keeps `done`/`error`; RIS and `state=clear` forget it) | `src/shared/program-status/` (`protocol.ts`, `osc-scanner.ts`, `records.ts`, `query-responder.ts`, `protocol.test.ts`) |
| `crates/loomfox-agents/src/front.rs`: an agent's status from its title glyph (Claude Code's ✳ at rest, braille and quarter-circle spinners working, Gemini's ✦ ⏲ ◇ ✋), and a program's report outranking the title, with idle after work read as done | `src/shared/agent-status/title/agent-title-glyphs.ts`, `agent-title-status.ts`, `agent-title-core.ts`, `src/shared/program-status/agent-status-projector.ts` |
| `skills/loomfox-cli/SKILL.md`, `skills/loomfox-orchestration/SKILL.md`, `crates/loomfox-core/src/agent_skill.rs` (`SKILLS`): splitting the agent skill in two, one for the command and one for coordinating (who coordinates, dispatch with dependencies, the done report waking the caller by mail rather than polling a terminal), with a description that says when to use each; both installed together as bundled skills | `skills/orca-cli/SKILL.md`, `skills/orchestration/SKILL.md`, `src/shared/skills/bundled/bundled-skill-plan.ts` |
| `crates/loomfox-core/src/git.rs` (`default_base`), `crates/loomfox-core/src/task.rs` (`start_noting`): a new worktree's default base (the branch `origin/HEAD` points at, else origin/main, origin/master, main, master, matched exactly) | `src/shared/git/refs/git-default-base-ref.ts` |
| `app/src/shell/organisms/agent_cards.rs`: Code's Projects as worktree cards (main first, marked primary, with its branch line), each listing the agents working in it with their tool's mark, and folding | `WorktreeCards.tsx`, `AttachedWorktreeCards.tsx`, `WorktreeCard` in `sidebar/worktree-list/` |

```
MIT License

Copyright (c) 2026 Lovecast Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## T3 Code

The phone helper's service and its Tailscale check follow T3 Code
(https://github.com/pingdotgg/t3code, MIT): `t3 service install` and
`packages/tailscale/src/tailscale.ts`. No code was copied. What we follow: reading the user's own
`tailscale status --json` with a time limit (`BackendState`, `Self.TailscaleIPs`, `Self.DNSName`
with its last dot dropped), never bundling Tailscale or changing its settings, and keeping
stderr out of what is kept, since it can hold an auth key.

| Loomfox | Follows T3 Code's |
|---|---|
| `crates/loomfox-bridge/src/tailscale.rs` | `packages/tailscale/src/tailscale.ts` |
| `crates/loomfox-bridge/src/helper/unit.rs` | `t3 service install` |

## Paperclip

Companies mode follows ideas from Paperclip (https://github.com/paperclipai/paperclip), read at
commit `ca210758`. No code was copied; Loomfox stores everything as files in the company folder
and is written anew in Rust. The parts below follow Paperclip's design closely enough that we
credit them here.

| Loomfox | Follows Paperclip's |
|---|---|
| `crates/loomfox-core/src/approval.rs`, `app/src/shell/pages/companies_pages.rs` (approval cards): approvals a worker asks for (publish, hire, budget, decision), with Approve / Request changes / Decline and the decision kept with a note | `server/src/services/approvals.ts`, `ui/src/pages/Approvals.tsx`, `ApprovalDetail.tsx` |
| Hire approvals: a proposed worker that can't take tasks until you approve, and is removed if you decline | `server/src/services/hire-hook.ts`, `packages/paperclip-runner/src/protocol-actions/hire-agent.ts` |
| `crates/loomfox-core/src/usage.rs`, `app/src/shell/templates/companies.rs`: monthly budgets per worker and per company, a soft alert and a hard stop that pauses the worker until the budget is raised | `server/src/services/budgets.ts`, `budget-enforcement-worker.ts`, `budget-resume-continuation.ts`, `ui/src/pages/Costs.tsx` |
| `app/src/shell/templates/companies.rs` (Home, Needs you): one inbox of what waits on you, and a dashboard of workers, tasks, spend and what runs now | `ui/src/pages/Inbox.tsx`, `ui/src/pages/Dashboard.tsx` |
| `app/src/shell/pages/companies_pages.rs` (Org chart): workers under who they report to, with a reporting-line picker | `ui/src/pages/Org.tsx`, `ui/src/pages/OrgChart.tsx` |
| `app/src/shell/organisms/setup_guide.rs`, `app/src/shell/molecules/foxes.rs` (Companies): setting up a company with no workers in Paperclip's order (hire the first worker, choosing its agent with Claude Code recommended, then "{name} is ready to work" and give it a first task; also the first-run flow's "Hire your first worker" step), and one-line empty states with their action on Workers, Org chart, Needs you and Spend | `ui/src/components/OnboardingWizard.tsx`, `ui/src/components/new-agent/`, `ui/src/components/EmptyState.tsx`, `ui/src/pages/Agents.tsx`, `Org.tsx`, `Costs.tsx`, `Inbox.tsx` |

```
MIT License

Copyright (c) 2025 Paperclip AI

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Loomfox connectors list

`crates/loomfox-core/assets/connectors-index.json` is a copy of `dist/index.json`
from https://github.com/loomfoxSI/connectors (commit 7cc19c5), MIT licensed.
Its logos come from Simple Icons (https://simpleicons.org, CC0 1.0). Brand names
and logos belong to their owners and are used only to identify the service.

## Windows

No code was copied for the Windows port; two MIT-licensed crates are used as Windows-only
dependencies:

| Loomfox | Uses |
|---|---|
| `crates/loomfox-term/src/host_pty/windows.rs`: the session host's ConPTY | `portable-pty` 0.9 from WezTerm (https://github.com/wezterm/wezterm), MIT |
| `crates/loomfox-host/src/transport/windows.rs`: the session host's AF_UNIX socket | `uds_windows` 1 (https://github.com/haraldh/rust_uds_windows), MIT |
