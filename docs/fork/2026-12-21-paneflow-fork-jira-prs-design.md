# PaneFlow fork: Jira issues and pull requests per session — design

2026-12-21 · project · approaches chosen by Jan, choices marked *(my call)* are Claude's

Builds on the dots and resume-on-open forks:
[2026-12-18-paneflow-fork-dots-design.md](2026-12-18-paneflow-fork-dots-design.md),
[2026-12-19-paneflow-fork-resume-badges-design.md](2026-12-19-paneflow-fork-resume-badges-design.md)
and [FORK.md](../../FORK.md). The fork has been Jan's daily PaneFlow since 2026-12-19 (base tag v0.20.0).

## Intent

Jan works in many Claude Code sessions, one per PaneFlow tab. Most of that work belongs to a Jira
issue and ends in one or more GitHub pull requests. Today nothing in PaneFlow says which issue or
PR a tab is about, and getting from an issue to a session (or from a session to its PR) takes a
browser and some searching. Jan wants:

1. Each tab shows the Jira issues and GitHub PRs of its session as badges, with a dropdown when
   there is more than one of a kind (Jan).
2. A panel of the Jira issues assigned to Jan, for quick access. Its purpose is starting Claude
   sessions: picking an issue starts a Claude tab that works on it (Jan).
3. Claude registers the issues and PRs it works on through a tool, prompted by a skill: when it
   is handed an issue, starts working on one, or opens or picks up a PR (Jan).
4. Easy access to the PRs a session opened, with its linked Jira issues alongside (Jan).

## Goals

1. **Jira rail.** A right-hand rail lists Jan's assigned Jira issues (Jan chose the rail, option
   B of two mockups). Clicking an issue starts a Claude tab on it in the project selected in the
   sidebar. Dropping it on a project row starts the tab in that project (Jan).
2. **Issue handed to Claude.** The new tab runs Claude Code with a first message built from an
   editable template that names the issue. Claude reads the issue through its own Jira tools
   (Jan agreed to this way of forwarding).
3. **Links per session.** A tab's links come from three places: the issue it was started from,
   Claude's reports through two new MCP tools, and automatic detection from the tab's branch
   (Jan chose "Claude's reports plus automatic detection").
4. **Chips on the tab row.** A Jira chip and a PR chip sit on the tab's title line, before the
   status badge (Jan chose option A of two mockups). One link: a click opens it in the browser.
   More than one: the chip shows a count and a click opens a dropdown (Jan).
5. **A link can be removed** from the dropdown, and a removed link stays removed *(my call)*.
6. **Links survive restarts** of both kinds and the fork's resume-on-open.

## Non-goals

- **`/clear` as a new tab.** Jan wants a `/clear` to move the new conversation into a new tab,
  leaving the old tab waiting to resume its old conversation on click. That is the next, separate
  design (Jan agreed on the order). This design must not get in its way: see "Links follow the
  conversation".
- **No branch is created** when an issue starts a tab. The tab opens on the project's current
  checkout, as the fork's `+` does *(my call: Jan said "we can decide on that later")*.
- **No scanning of Jan's prompts for Jira keys.** Prompts mention related tickets in passing;
  the skill covers an issue Jan hands Claude (Jan did not object).
- **No editing of Jira from PaneFlow.** No transitions, comments or assignment; Claude has its own
  Jira tools for that.
- **No change to upstream's PR glyph** in the branch label or to its `sidebar_show.pr` setting.
- No upstream PR.

## Anti-goals

Any of these makes the work a failure, even if it otherwise works:

- Any network call, `gh` subprocess, Keychain access or file I/O on the GPUI render thread.
- The Jira API token stored or logged in plain text anywhere (`paneflow.json`, a fork file, a
  log line, an error toast), or sent anywhere but Jan's Jira site.
- A wrong automatic link that cannot be removed, or that comes back after it was removed.
- A Claude tool call that changes the links of any pane but its own.
- A click on an issue that already has a tab starts a second session (a drop on a project row may,
  on purpose).
- With Jira not set up, PaneFlow makes no Jira request and behaves as it does today, apart from
  the rail inviting Jan to connect.
- Any regression in resume-on-open, remembered badges or the status badges.

## Constraints

From FORK.md, upstream AGENTS.md and the earlier fork designs, all binding:

- Fork logic lives in `crates/paneflow-fork/`, `src-app/src/app/sidebar/fork_*.rs` and new files
  whose names start with `fork_`. Every change to an upstream file is a small hook point, listed
  in FORK.md's table (File | Function | Why).
- No comments in Rust, shell or configuration. Nothing declared after `mod tests`. No
  `elapsed()`-vs-`Duration` assertion in tests.
- The code builds on every platform. Jan's target is macOS Apple Silicon only; Linux and Windows
  need a working fallback or a documented stub (the Keychain especially).
- The embedded helpers keep their size caps. `paneflow-mcp` is about 420 KB of its 512 KiB, so
  the new tools forward JSON only: no HTTP client, no Jira code, no new dependency in it.
- `--locked` everywhere. A new dependency (for the Keychain, say) needs `cargo deny check` and a
  committed lockfile.
- Gates: `cargo fmt --check`, clippy `--all-targets -D warnings`, nextest `--profile ci` with
  `ZTS_STATE_DIR="$(mktemp -d)"`, the wallclock check, and `scripts/check-helper-sizes.sh` since
  `paneflow-mcp` changes. This Mac has no Xcode, so builds use
  `--features gpui_platform/runtime_shaders` (FORK.md, "Dev build").
- Commits in upstream style (`feat(fork): …`), with no AI attribution and no Co-authored-by.
- Development never touches `~/.paneflow` or the live app. Manual checks use
  `PANEFLOW_HOME=~/.paneflow-fork-dev`.
- Text from Claude (a key, a URL) and from Jira (a summary, a status) is untrusted input. Claude's
  values are validated against a strict pattern before they are stored, drawn or opened; Jira's
  text is only drawn, or passed to Claude through the environment, never typed into a shell.

## How it works today (v0.20.0 plus the earlier forks)

- **PRs.** Upstream looks up one PR per (repo root, branch) with
  `gh pr list --head <branch> --state all --json number,state,isDraft --limit 10` and keeps the
  best one (`src-app/src/app/pull_request.rs`, cached 5 min, with a 10 min backoff when `gh`
  fails). It is off by default (`sidebar_show.pr`). On a tab it appears only as a glyph inside the
  branch label, shown when the tab has its own checkout; on a folded project row it is a lane. It
  is never clickable and no URL is built. `PullRequest` holds only `{number, state}`.
- **Tab rows** are one line: title (14 px), optional branch label and diffstat, the fork's status
  badge on the right (`sidebar/tab_row.rs`, `sidebar/lane.rs`, `sidebar/fork_dot.rs`).
- **Starting Claude.** The fork's `open_claude_tab` (`app/fork_claude_tab.rs`) launches the
  palette's Claude Code preset. A launch is a `SurfaceLaunch { command, env }`; the command comes
  from `AgentCommandSpec` (`agent_launcher.rs`), whose `render_shell_command` joins plain tokens
  without quoting (it `debug_assert`s each is `[A-Za-z0-9-_.=]`), and `clear_then` types it into
  the pane's shell as keystrokes. So nothing free-form may go into the command text. Claude Code
  takes a first message as a positional argument (`claude "…"`) and starts working on it in an
  interactive session.
- **Where Claude works.** Jan's tabs share the project's checkout; none has its own PaneFlow
  checkout. Claude creates git worktrees mid-session (`ipsos-elis-hub` has ten under
  `.claude/worktrees/`, each on a `feature/CXMDEV-…` or `hotfix/CXMDEV-…` branch) while the main
  checkout sits on its own branch. PaneFlow gets Claude's `cwd` only at SessionStart, but Claude's
  transcript records the `cwd` of every entry, and the app already reads the transcript off-thread
  when a turn ends (`app/ipc_handler/transcript.rs`).
- **Which conversation a tab runs.** Claude's SessionStart hook reports its session id from the
  pane; PaneFlow records it as the terminal's `AgentSessionRef { runtime, id, cwd }`, saves it per
  surface in `session.json` and keeps it through "Stop everything" (`forget_terminal_sessions`
  clears the host session but not `agent_session`). A new conversation in the same pane (a fresh
  `claude`, or `/clear`) replaces the id (`apply_agent_session_signal`). The hook drops Claude's
  `source` field (`startup`, `resume`, `clear`, `compact`), so PaneFlow cannot yet tell why.
- **Claude calling PaneFlow.** The `paneflow` MCP server (`crates/paneflow-mcp`) is installed for
  Claude Code. It identifies the calling pane by `PANEFLOW_SESSION_ID` (sent as `scope_session`)
  and reaches the app over the controller socket (`PANEFLOW_SOCKET_PATH`). Tools are JSON specs in
  `tools.rs` with a static manifest in `mcps/paneflow/tools/<name>.json` (drift-tested), a 4 KiB
  budget per tool and 16 KiB for the list. The app maps the session to a surface with
  `surface_for_session` (`host_agents.rs`). `paneflow-mcp-install` installs the
  `paneflow-conductor` skill into Claude's skills folder (`integrations.rs`).
- **Right rail.** The sessions rail (`app/sessions_sidebar.rs`, 300 px) is the only right rail. It
  belongs to one pane, has no action or shortcut and is not remembered.
- **Drag and drop.** Sidebar rows already take drops: tabs and projects reorder, and a pane
  dropped on the sidebar moves to a new tab (`sidebar/drop.rs`, `move_pane_to_new_tab`).
- **HTTP and secrets.** `ureq` 3 with rustls is already an app dependency (update checks, npm
  lookups). There is no Keychain code and no secret store.
- **Fork files** under `<home>/fork/` are written atomically off-thread through `FileSnapshot`
  (`app/fork_resume.rs`); `carried.json` and `last-dots.json` are keyed by Claude conversation id.

## Approaches

**How PaneFlow reaches Jira** — the one real choice, made by Jan:

1. **Directly, through Jira Cloud's REST API with an API token** — chosen by Jan. `ureq` is
   already there; the token lives in the macOS Keychain; site and email are set in Settings. Quick
   and nothing to install. PaneFlow holds a secret, and an expired token is pasted again.
2. Through Atlassian's CLI (`acli`) — not chosen. It logs in by itself, so PaneFlow holds no
   secret. But it is one more tool to install and keep logged in, every refresh spawns a process,
   and its output format can change between versions.
3. Dropped before the choice: reusing the token in Claude Code's mcp-atlassian config (PaneFlow
   reading another tool's secret), and running mcp-atlassian inside PaneFlow (a Python program to
   list issues).

**How Claude reports a link** — one sensible way, stated to Jan without objection: two new tools
in the existing `paneflow` MCP server, which forward to a new app IPC method. A `paneflow link`
CLI verb was dropped: Claude would need Bash permission for it, and it is less discoverable than
a typed tool. A file Claude writes and PaneFlow watches was dropped: untyped, and it needs its own
pane-to-conversation mapping.

**How an issue reaches Claude** — Claude Code's first-message argument, from a template (Jan
agreed). Dropped: PaneFlow pasting the issue text into the prompt (long, loses comments and
attachments, repeats what Claude's Jira tools do), and typing into Claude after it starts without
pressing Enter (timing-dependent, can lose keystrokes).

**Which branch automatic detection reads** (raised by the builder check, chosen by Jan):

1. **The branch of the folder Claude works in, skipping the project's shared checkout** — chosen
   by Jan. A session in its own worktree gets that worktree's links; a session in the shared
   checkout gets links only from the launch and from Claude.
2. The folder Claude works in, the shared checkout included — not chosen. Every tab working in the
   shared checkout would show the same issue and PRs, and all would count as "in a tab".
3. No branch detection — not chosen. It leans entirely on the skill firing.

Dropped before the choice: the tab's PaneFlow checkout (`tab_row_branch`), as first written. In
Jan's setup every tab of a project would show the main checkout's issue and the worktree branch
each session works on would never be read.

**Where the chips sit** (mockups shown to Jan):

- A. On the title line, before the status badge — chosen by Jan. A row stays one line.
- B. On a second line under the title — not chosen. Roomier, but rows get uneven heights.

**Where the issue list lives** (mockups shown to Jan):

- A. A section in the left sidebar under the projects — not chosen.
- B. A right-hand rail toggled from the title bar or a shortcut — chosen by Jan.

## Decided

### 1. The Jira rail

- **Place.** A right-hand rail, about the sessions rail's width (300 px), toggled from a
  title-bar button, a keyboard shortcut and the command palette (Jan chose the rail; the three
  toggles are my call). Only one right rail is open at a time: opening the Jira rail closes the
  sessions rail and the other way round *(my call)*. Whether it is open is remembered across
  restarts, in a fork file rather than upstream's `window-state.json` *(my call)*.
- **Content.** A header with the issue count, a refresh button and a close button; a filter
  field; then one row per issue: key, priority, Jira status, summary (mockup B). Issues come from a
  JQL query set in Settings, by default
  `assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC` *(my call: only
  unfinished issues, most recently updated first; Jan agreed)*.
- **Refresh.** When the rail opens, every 5 minutes while it is open, and on the refresh button
  *(my call)*. The last good list is kept in a fork cache file, so the rail shows something at once
  after a restart and while Jira is unreachable *(my call)*. A failed refresh keeps the list and
  shows a quiet "couldn't refresh" line with the reason (never the token).
- **Not set up.** With no site, email or token, the rail shows a single "Connect Jira" prompt that
  opens the Settings section. No request is made.
- **"In a tab".** An issue is marked when any open tab, live or waiting to resume, has its key
  among its links (mockup B's "● in a tab").

### 2. Starting a session from an issue

- **Click** on an issue: if a tab already has it, PaneFlow switches to that tab (the first in
  sidebar order) and starts nothing *(my call; Jan agreed)*. Otherwise it opens a new Claude tab in
  the project selected in the sidebar, which is the workspace on screen (Jan chose this over
  remembering a Jira-project mapping or asking each time).
- **Drop** on a project row: always opens a new Claude tab in that project, even when a tab already
  has the issue, because a drop is deliberate (Jan proposed the drop; always-new is my call, and
  Jan agreed). The drop target highlights as other sidebar drops do.
- **The launch** is exactly the fork's `+` launch (the palette's Claude Code preset, its flags,
  env and profile, through `open_tab_with_surface`), plus the first message. Its failure modes are
  the `+` ones: a hidden Claude Code opens the picker with the reason; the tab limit shows the
  toast.
- **The first message travels in the pane's environment**, never in the command text *(my call,
  from the builder check)*. The launch adds `PANEFLOW_FORK_FIRST_MESSAGE` to the
  `SurfaceLaunch` env, and the command gains one fixed reference to it in the pane shell's own
  syntax: `"$PANEFLOW_FORK_FIRST_MESSAGE"` for zsh, bash and fish, `$env:PANEFLOW_FORK_FIRST_MESSAGE`
  for PowerShell. The shell passes the value as one argument without interpreting it, so no text
  from Jira or the template is ever typed into the shell. A shell without a safe form (cmd) gets
  no first message and the tab starts plain Claude, with the link still set.
- **The first message** comes from a template in Settings. Default *(my call)*:
  `Work on Jira issue {key}: {summary}. Read it with your Jira tools first.` `{key}` and
  `{summary}` are filled in; the summary is cut to one line. Jan can make it "read it, summarize it
  and wait for me", or "create a worktree for it first", instead (Jan agreed to a template).
- **The tab** is titled `{key} {summary}` in a way upstream's auto-naming does not overwrite *(my
  call; Jan agreed)*, and it has the issue as a link from the start, before Claude says anything.

### 3. Links

- **A link** is a Jira issue key or a GitHub PR, with where it came from: `launch`, `claude` or
  `branch`. Keys match `^[A-Z][A-Z0-9_]+-[1-9][0-9]*$`. PRs are stored as their canonical URL
  `https://<host>/<owner>/<repo>/pull/<n>`; anything else is refused.
- **Links follow the conversation.** They are stored per Claude conversation id, which is what
  survives both quit modes and resume-on-open. When a new conversation starts in a tab that
  already has links, they carry over to it *(my call: quitting Claude and starting it again in the
  same tab is still the same work)*. Until the `/clear` design lands, a `/clear` therefore keeps
  the links too; that design will make the old conversation keep them and the new tab start with
  only its branch's links. The store must make that a small change: links are keyed by
  conversation, and carrying over is one explicit step.
- **A link known before the conversation id** (the launch link) is held on the surface and
  attached when Claude's SessionStart records the id.
- **Automatic detection from the branch Claude works on** (Jan chose detection, and option 1 of
  "Which branch automatic detection reads"):
  - **The folder.** The fork follows the folder the conversation works in: its SessionStart `cwd`
    at first, then the `cwd` of the transcript's latest entry each time a turn ends, read off the
    render thread from the transcript upstream already reads. No change to `paneflow-ai-hook`.
  - **The branch** is that folder's current branch, read through the `git` CLI
    (`git_command.rs`, `GitProfile::Probe`) off the render thread, whenever the folder changes and
    when a turn ends.
  - **Skipped:** a folder inside the project's shared checkout (the workspace's own checkout,
    `ws.worktree_root`), a folder outside any git repo, a detached HEAD, and the repo's default
    branch. A folder in a linked worktree, or in a tab's own PaneFlow checkout, counts.
  - A Jira key in that branch's name (`feature/CXMDEV-1683-…`) becomes a `branch` link, but only
    after Jira confirms the issue exists, so `fix/UTF-8-names` never shows `UTF-8` *(my call)*.
    Without a Jira connection, no branch keys are shown.
  - Every PR whose head is that branch, in that folder's repo, becomes a `branch` link: all of
    them, not upstream's single best one. The fork runs its own
    `gh pr list --head <branch> --state all --json number,title,state,isDraft,url` in that folder,
    with the same space env, timeout, 5 min cache and backoff as upstream's lookup.
  - **Branch links follow the branch** *(my call, from the builder check)*. When the conversation
    moves to another branch, or into the shared checkout, its `branch` links are replaced by the new
    branch's (or by none); they never pile up. The last set is saved with the conversation, so a
    waiting tab shows its chips. `launch` and `claude` links are never replaced this way.
- **Only tabs with a Claude conversation have links.** A shell, Codex or opencode tab shows no
  chips *(my call, from the builder check: links are stored per conversation)*.
- **Removing** a link (✕ in the dropdown) removes it from that conversation and remembers it as
  dismissed, so branch detection does not bring it back. A link Claude reports again after Jan
  removed it is added again: an explicit report wins *(my call)*.
- **Details for display.** For each linked key, PaneFlow fetches summary, status and issue URL
  from Jira (cached with the rail's list). For each linked PR, it fetches number, title, state and
  draft through `gh pr view <url> --json …` (5 min cache). Without them, a chip still shows the key
  or `#<n>` parsed from the URL.

### 4. Claude's tools and the skill

- **Two MCP tools** in `paneflow-mcp`: `link_jira_issue { key }` and `link_pull_request { url }`.
  They forward to a new app IPC method with the caller's `scope_session`. The app resolves the
  session to its surface and that surface's conversation, validates the value, stores it as a
  `claude` link and redraws. A call from a pane with no Claude conversation, or with a malformed
  value, gets a plain error saying why. A call can only touch its own pane's links.
- **Tool descriptions** say when to call them, so Claude can use them even without the skill.
- **The skill** (`paneflow-links`, in `skills/`, installed by `paneflow integrations install
  claude-code` next to `paneflow-conductor`) tells Claude to call:
  - `link_jira_issue` when Jan hands it an issue (key or URL), or when it starts working on one;
  - `link_pull_request` right after `gh pr create` prints the PR URL, and when it is asked to work
    on, review or fix an existing PR;
  - neither for an issue or PR that is only mentioned in passing.
- **Permissions.** Each tool call goes through Claude Code's permission prompt until Jan allows
  `mcp__paneflow__link_jira_issue` and `mcp__paneflow__link_pull_request`. The install does not
  change Jan's Claude permissions; FORK.md says how to allow them.

### 5. Chips and dropdown on the tab row

- **Place.** On the title line, before the status badge: the Jira chip, then the PR chip (mockup
  A). A tab without links of a kind has no chip of that kind.
- **Looks.** The Jira chip: a small blue diamond and the key. The PR chip: the PR glyph coloured by
  state (upstream's `PrState::color`) and `#<n>`. With several of a kind: `CXMDEV-1702 +1`, or
  `2 PRs ▾` with the glyph in the most important state's colour (open > draft > merged > closed,
  upstream's rank).
- **Click.** One link: opens it in the browser through `open_external_url` (Jira:
  `<site>/browse/<key>`; PR: its URL). Several: opens a dropdown listing each with its glyph,
  title or summary, and repo and state (PRs) or Jira status (issues), and a ✕ per item; clicking
  an item opens it. A click on a chip never selects the tab underneath.
- **Tooltip.** One link: its summary or title and state. Several: the count by state.
- **Narrow sidebar.** The title shrinks first; below a width where both chips no longer fit
  beside a minimum title, each chip shrinks to its glyph and a count *(my call, shown in mockup
  A's note)*.
- **Waiting tabs** (resume-on-open) show their chips like live ones.
- **Folded project rows** show no chips *(my call: the status badge already carries the row's
  urgency, and the chips belong to tabs)*.

### 6. Jira access and Settings

- **A "Jira" section in Settings** holds: the site URL, the account email, the API token, the JQL
  query and the first-message template *(my call: one place; Jan agreed to "paste it once in
  Settings")*.
- **The token** goes into the macOS Keychain and is never shown again: the field shows "saved" with
  a Replace and a Remove button. It is stored through GPUI's credential API
  (`cx.write_credentials`, keyed by the site URL with the email as the account), which is the
  Keychain on macOS and the platform's secret store on Linux and Windows, so no new dependency is
  needed. A non-empty `PANEFLOW_JIRA_API_TOKEN` environment variable overrides it on every platform,
  and the section says so *(my call; refined while planning, after finding GPUI's credential API)*.
- **Site, email, JQL and template** are stored in a fork file, `<home>/fork/jira.json`, not in
  `paneflow.json`, so upstream's config schema is untouched *(my call)*.
- **Requests** use Jira Cloud's REST API v3 with basic auth (email and token): the JQL search
  (`/rest/api/3/search/jql`, fields `summary,status,priority`) and the issue read for linked keys,
  both off the render thread with a timeout. A 401 or 403 says the token needs replacing.

### 7. Persistence

All in fork files under `<home>/fork/`, written atomically off the render thread through the same
`FileSnapshot` machinery as `carried.json`:

- `links.json`: per conversation id, its links (value, source) and its dismissed values.
- `jira.json`: the settings above, without the token.
- `jira-cache.json`: the last good issue list and the details of linked keys, with when they were
  fetched.
- The rail's open state, in one of these or its own small file.

A conversation's entry goes at the next startup once no restored tab records its conversation
*(my call; refined while planning, so a tab reopened from the undo history within a run keeps its
links)*.

### 8. Expected hook points

The builder adds each to FORK.md's table. Expected, at minimum: the title-bar toggle
(`window_chrome/title_bar.rs`); mounting the rail and the action listeners (`app/render.rs`); the
action, its registry entry and default key, and the command palette entry
(`app/actions.rs`, `keybindings/registry.rs`, `keybindings/defaults.rs`,
`app/command_palette/catalog.rs`); closing the Jira rail when the sessions rail opens
(`app/sessions_sidebar.rs`); the drop on a project row (`sidebar/workspace_row.rs`); the chips on
the title line (`sidebar/tab_row.rs`); the two tools, their manifests and the bridge call
(`crates/paneflow-mcp`, `mcps/paneflow/tools/`); the IPC route and capability
(`app/ipc_handler/`, `gates.rs`); the skill install (`crates/paneflow-mcp-install`); the Settings
section (`settings/tabs/`); loading the fork globals (`app/bootstrap.rs`); the launch link and
carry-over where the conversation id is recorded (`terminal/view/conversation.rs` or the
`AgentSessionChanged` arm, as the resume fork does); the first message's env and shell
reference in the launch (`app/fork_claude_tab.rs`, and wherever the launch command is built); and
handing the turn-end transcript read's latest `cwd` to the fork (`app/ipc_handler/transcript.rs`
or its caller).

## Left to the builder

- The Keychain mechanism: the `security` command or a crate (a crate needs `cargo deny`), as long
  as the token never appears in a process's arguments or a log.
- The IPC method's name and shape, the file schemas and the cache lifetimes beyond those stated.
- The exact glyphs, chip widths, the narrow-sidebar threshold, and the Settings section's layout,
  following DESIGN.md and the fork's badge geometry.
- The default shortcut, avoiding existing bindings.
- The skill's exact wording and the tool descriptions, within the schema budgets.
- How the "in a tab" mark and the click-to-switch find tabs across workspaces.
- How the latest `cwd` is taken from the transcript (its last entry, within upstream's read cap).
- Tests: link validation, carry-over, dismissal against branch detection, branch links replaced
  when the folder moves, the shared checkout and default branch skipped, the launch link before
  SessionStart, the first message never in the command text, chip collapse rules, tool scoping to
  the calling pane, and that no request is made without a Jira connection.

## Follow-up

**`/clear` as a new tab** (next design, agreed with Jan): on a `/clear`, PaneFlow moves the live
Claude pane, now running the new conversation, into a new tab, and the old tab keeps a fresh shell
that resumes the old conversation when opened, with its title, links and remembered status. It
needs the hook to keep Claude's SessionStart `source`. Open questions for it: which tab gets
focus, what happens to the other panes of a split tab, and whether a `/clear` on an empty
conversation stays put.
