# PaneFlow fork: setup and Jan's status dots in the sidebar — design

2026-12-18 · project (small) · fork chosen by Jan, dot behaviour approved by Jan

This document will move into the fork's repository once it exists.

## Intent

Jan runs many Claude Code sessions. In Zed he tells them apart by a coloured dot that his own hook
(`~/.claude/hooks/zed-thread-status/status.sh`, design in `DESIGN.md` beside it) puts in front of each
terminal title. He is moving to PaneFlow (github.com/arthjean/paneflow, Rust + GPUI, GPL-3.0), a
terminal workspace for coding agents, to get a sidebar of only the sessions he is working in,
grouped by project.

PaneFlow's sidebar shows an agent's state only when the agent declares it with OSC 7501. Claude
Code declares five states at most, and in Jan's setup it declares none (`program_status_capable:
false`; the likely cause is `CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1`, which his hook needs). Jan's hook
knows more: a turn that ends with an open question, and a turn that ends while background work
still runs. Jan wants those six states in PaneFlow's sidebar, so he is forking PaneFlow.

This is the first of three pieces: (1) fork setup, (2) the dots — this document; (3) a Jira panel,
designed separately later.

## Goals

1. A fork of PaneFlow that Jan builds and runs on his Mac (Apple Silicon) as his daily PaneFlow.
2. Everywhere the sidebar shows a Claude session's status, it shows Jan's dot in place of
   PaneFlow's own status (spinner, "Need you", "Done", "No status" badge): Agents section rows, tab
   rows in the folder tree, and the "Group by: Status" groups *(my call: the tab row is the session
   row in the folder tree)*. A tab with several Claude panes shows the most urgent of their dots.
3. Every project (workspace) row shows the most urgent dot among its Claude sessions, in this
   order: 🟡 > 🔴 > 🔵 > 🟣 > 🟢 > ⚪.
4. 🟡, 🔴 and 🟢 send PaneFlow's existing macOS notifications (Jan). This is switched on in
   configuration: `agent_panel.notify_when_agent_waiting: "PrimaryScreen"` in the fork's
   `paneflow.json`, which skips a banner while the session's pane is in view. No fork code is
   needed for it.
5. Sessions that are not Claude, or that have no state file, keep PaneFlow's normal status.
6. Rebasing the fork onto a new upstream release stays a short job: fork code is isolated and
   documented.

## Non-goals

- The Jira panel (piece 3).
- Changing `status.sh` or its state files.
- Dots for agents other than Claude Code.
- Sending the change upstream.
- Linux or Windows builds, signing or notarizing the fork's app.

## Anti-goals

- Fork changes spread over many upstream files, so that every rebase turns into conflict work.
- A dot that lies: a stale state file showing 🔵 for a Claude process that has exited.
- A slower worker or sidebar (for example heavy polling of the state folder).
- PaneFlow's own status for other agents broken or changed.
- The fork's app updating itself to the official release and silently losing the fork.

## Constraints and facts

- **Upstream moves fast.** `main` has 822 commits since v0.20.0 (2026-11-19, the latest release).
  In that month `crates/paneflow-serve/src/state.rs` changed in 14 commits and
  `src-app/src/app/sidebar/agents_section.rs` in 17.
- **Upstream rules** (`AGENTS.md`): `cargo fmt --check`, `cargo clippy --workspace --all-targets
  --locked -- -D warnings`, `cargo nextest run --workspace --locked --profile ci`. The toolchain is
  pinned by `rust-toolchain.toml`: Rust 1.98.0 at v0.20.0, 1.100.0 on `main`. rustup is installed
  on Jan's Mac. `main` also adds `scripts/check-source-hygiene.sh`, which forbids comments in code
  and configuration and documentation files outside an allowlist. It does not exist at v0.20.0,
  but it will once the fork rebases onto a newer release. The terminal engine comes from
  `scripts/fetch-libghostty.sh`; macOS bundling is `scripts/bundle-macos.sh`.
- **Where status shows** (default settings, `sidebar_show.status` on):
  - Agents section rows (`agents_section.rs`)
  - workspace rows (`workspace_row.rs`)
  - every tab row under a workspace (`tab_row.rs` → `infer_lane` → `render_lane_slot`)
  - the tab groups of the "Group by: Status" view (`status_groups.rs`)
- **Notifications** (v0.20.0):
  - One switch controls them all: `agent_panel.notify_when_agent_waiting`. It defaults to `Never`,
    and Jan has no `~/.paneflow/paneflow.json`, so today PaneFlow notifies him of nothing.
    `PrimaryScreen` turns them on and skips a notification while the pane is in view.
  - The worker raises "needs input" both for `Attention` and for `Errored`.
  - The desktop's `deliver_worker_notification` (`host_agents.rs`) records the unread "Done" mark
    and fires the "finished" notification in the same step.
- **How the worker decides status today.** `paneflow-serve` reduces each session's state:
  `agent_declaration()` / `declared_verdict()` in `crates/paneflow-serve/src/state.rs` turn the
  OSC 7501 declaration into `Status` (`Busy`, `Idle`, `Attention`, `Errored`). Notifications, the
  unread flag, `paneflow ps`, `paneflow wait` and the desktop sidebar all follow that `Status`. Both
  functions exist in v0.20.0 and on `main`.
- **How the sidebar draws it.** `src-app/src/app/sidebar/agents_section.rs`: `AgentRow`,
  `AgentGroupStatus` (groups Need you / Error / Done / Working / Idle / No status) and
  `render_agent_status()`; workspace summaries go through `lane.rs` (`render_lane`).
- **The session id matches.** PaneFlow's own Claude hooks store the Claude session id as
  `activity.provider_session_id`. Jan's hook names its state files by the same id:
  `13908b1a-….main` exists for PaneFlow's session with `provider_session_id 13908b1a-…`.
- **The state files** (written by `status.sh`):
  - Folder: `$ZTS_STATE_DIR`, else `$TMPDIR/zed-thread-status`. PaneFlow's worker and the Claude
    processes in its panes share the same `TMPDIR` (checked:
    `/var/folders/mt/…/T/`).
  - `<sid>.main`: one line, `new | working | waiting | done | background | error`. Written to a
    temp file and renamed into place.
  - `<sid>.sub.<agent_id>`: empty marker, present while a subagent's request waits on Jan.
  - `<sid>` is the session id with every character outside `[A-Za-z0-9_-]` replaced by `_`.
  - What the session shows: 🟡 if any `.sub.*` marker exists, else the `.main` state.
- PaneFlow has an update check (`about_dialog.rs`, `process_update_check` in `bootstrap.rs`).

## Approaches

**How to customise PaneFlow**
1. **Fork** — chosen by Jan. Full control; costs a rebase per upstream release.
2. Contribute upstream — rejected: the author deliberately takes turn state only from the agent's
   own declaration (blog post "Agent status in Paneflow: from screen rules to OSC 7501"), so
   hook-derived states would most likely be refused.
3. Own GPUI app with PaneFlow as reference — rejected for now: weeks of work.

**How the dots reach the fork**
- **a. The fork reads `status.sh`'s state files** — chosen (approved by Jan). `status.sh` stays as
  it is, PaneFlow already knows each pane's session id, and Zed keeps working unchanged.
- b. `status.sh` also writes OSC 7501 — rejected: OSC 7501 has five states, so 🟣 would need a
  non-standard key, and it ties the hook to PaneFlow.
- c. Re-implement `status.sh`'s rules in Rust inside the fork — rejected: two copies of the same
  rules drift apart.

## Decided

**Dot behaviour** (approved by Jan, with my calls marked):

| State | Dot | Worker `Status` | macOS notification | Agents group |
|---|---|---|---|---|
| `working` | 🔵 | Busy | none | Working |
| `waiting`, or any `.sub.*` marker | 🟡 | Attention | "Needs input" | Need you |
| `done` | 🟢 | Idle, marked unread as PaneFlow does for Done | "finished" | Done until Jan has opened it, then Idle; the dot stays 🟢 until his next prompt (Jan) |
| `background` | 🟣 | Busy *(my call: Claude may still come back)* | none | Working *(my call)* |
| `error` | 🔴 | Errored | the worker's error notification ("needs input" in v0.20.0) | Error |
| `new` | ⚪ | Idle | none | Idle |

- The dot applies only while PaneFlow sees the Claude process running. Once it has exited, the
  state file is ignored and PaneFlow's own behaviour applies *(my call, against stale files)*.
- An unknown value in `.main`, or no `.main` and no marker: PaneFlow's own behaviour.
- The dot changes in the sidebar within about a second of `status.sh` writing the file. Watch the
  folder (renames included) rather than poll it heavily.
- Each dot gets a tooltip in words: Working, Needs you, Done, Background task running, Error,
  New / idle *(my call)*.
- A project row whose workspace also has other agents ranks everything in one urgency order
  *(my call)*. Claude sessions count by their dot; other agents count by their PaneFlow state at
  the same level (Need you = 🟡, Error = 🔴, Working = 🔵, Done = 🟢, Idle = ⚪). The row shows the
  winner as a dot if it is a Claude session, or as PaneFlow's badge if it is another agent.
  PaneFlow's PR glyph keeps its upstream behaviour, and ⚪ counts as idle for it.

**Code layout** *(my calls)*
- Fork code lives in its own crate, `crates/paneflow-fork`, plus at most a small module in
  `src-app` for drawing, if GPUI types make that necessary.
- Upstream files change only at a few hook points, each a single call into fork code. Hook points
  are found by searching for the crate name; they carry no comments (upstream's hygiene script
  forbids them).
- Expected hook points: about 15 small spots in about 11 upstream files, in four groups. The
  implementation plan lists them one by one.
  1. the worker, where the declaration becomes `Status`
  2. the session's wire value (`to_value()`), adding a `fork_dot` field so the desktop and
     `paneflow ps --json` see the dot
  3. the sidebar's status drawing: agent rows, tab rows, the status groups, and the workspace
     summary
  4. build plumbing: the workspace member list, the update check, and the hygiene allowlist for
     `FORK.md` once the base includes that script
- `FORK.md` at the repo root lists every hook point (file, function, why) and the rebase steps.

**Fork setup** *(my calls, except where marked Jan)*
- A public GitHub fork of `arthjean/paneflow` under `Creeperface01` (Jan). Local clone at
  `~/github/paneflow`, with remote `upstream` pointing at `arthjean/paneflow`.
- Commit messages follow upstream's style, for example `feat(sidebar): show status dots`, not
  Jan's Jira format (Jan).
- The fork's `main` is the latest upstream release tag (v0.20.0 today) with the fork's commits on
  top. Rebase onto each new release tag, not onto upstream `main`.
- The fork's build checks no updates and never installs the official release.
- During development the fork runs with its own `PANEFLOW_HOME`, so it doesn't touch the official
  app's sessions. Once it works, it replaces the official app in `/Applications`. At that switch,
  stopping the running sessions once is acceptable: their Claude conversations resume with
  `claude --resume`.

**Done means**
- Upstream's full gate as it stands at the base tag passes: fmt, clippy, nextest, plus the
  hygiene script once the base has it. Hook points carry no comments either way.
- Fork tests cover:
  - reading state files: every state, marker precedence, missing or garbage files, id
    sanitisation, an exited process
  - the mapping to `Status` and notifications
  - the most-urgent ordering
  - a worker test showing that a state-file change moves the session's status and raises "Needs
    input"
- A manual check with real Claude sessions in the fork's app shows each dot, the project-row
  summary and the 🟡 notification.

## Left to the builder

- The exact mechanism inside the worker: synthesising a declaration, or an override next to
  `declared_verdict()`. The requirement is that notifications, unread, `ps` and `wait` follow the
  dot.
- How the dots are drawn: drawn circles in matching colours, or emoji.
- How the update check is disabled.
- The bundle id or name of the fork's app, and how the dev build sets `PANEFLOW_HOME`.
- Which crate dependency to use for watching the folder.

