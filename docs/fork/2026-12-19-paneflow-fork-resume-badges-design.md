# PaneFlow fork: Claude on `+`, resume on open, remembered status, status badges — design

2026-12-19 · project · approaches chosen by Jan, choices marked *(my call)* are Claude's

Builds on the dots fork: [2026-12-18-paneflow-fork-dots-design.md](2026-12-18-paneflow-fork-dots-design.md)
and [FORK.md](../../FORK.md). The fork runs as Jan's daily PaneFlow since 2026-12-19 (base tag
v0.20.0).

## Intent

Jan works in many Claude Code sessions, one per PaneFlow tab, grouped by project (workspace). Four
frictions remain:

1. Starting a session takes two steps: `+` on the project opens a picker whose default is a plain
   Terminal, and Claude Code has to be picked every time.
2. After a restart that ended the sessions ("Stop everything and quit", a reboot), PaneFlow resumes
   every recorded conversation at once at startup. Jan wants a tab's conversation to resume only
   when he opens that tab *(the reason is my guess, which Jan did not correct: he doesn't want
   every old Claude starting at once, only the ones he goes back to)*.
3. After such a restart a tab shows no status at all, so Jan can't see which sessions were done,
   waiting on him, or cut off mid-task.
4. The status dot is too easy to miss. Jan: "show some badge instead of just dot. Dot is quite slow
   in UI" *(read as "small"; Jan did not correct that reading)*.

## Goals

1. **`+` starts Claude Code.** The `+` on a project row starts a new tab in that project running
   Claude Code, with no picker (Jan).
2. **Resume on open.** After a restart that ended the sessions, a tab's recorded conversation
   resumes when the tab is opened, not at startup (Jan).
3. **Remembered status.** Until it resumes, a waiting tab shows the status its session last had
   (Jan), drawn so it can't be mistaken for a live one.
4. **Badges.** Every place the fork draws a dot draws a coloured pill with a word instead (Jan
   chose option A of three mockups).

## Non-goals

- No change to how a live status is derived: the dot rules, the urgency order
  🟡 > 🔴 > 🔵 > 🟣 > 🟢 > ⚪, and the notifications all stay as in the dots design.
- No change to the new-tab shortcut ⌘⌥T or the tab menu's "New branch". Both still open the
  picker (Jan).
- No new setting. Upstream's `agents.restore_conversations` stays the one switch: `false` turns
  resuming, and therefore resume-on-open and remembered status, off *(my call)*.
- No upstream PR, no Jira panel (a separate, later piece).

## Anti-goals

Any of these makes the work a failure, even if it otherwise works:

- A tab that was never opened starts Claude anyway.
- A remembered status can be mistaken for a live one.
- A remembered 🟡 or 🔴 sends a notification after a restart.
- A conversation that is still waiting is lost because Jan quit with "Keep sessions running"
  before opening its tab.
- Any file I/O or subprocess on the GPUI render thread.

## Constraints

From FORK.md, upstream AGENTS.md and the dots design, all binding:

- Fork logic lives in fork-owned files: `crates/paneflow-fork/`,
  `src-app/src/app/sidebar/fork_dot.rs`, and new files whose names start with `fork_`
  *(my call: this widens the rule from two places to fork-named files)*. Every change to an
  upstream file is a small hook point listed in FORK.md's table (File | Function | Why).
- No comments in Rust, shell or configuration. Nothing declared after `mod tests`. No
  `elapsed()`-vs-`Duration` assertion in tests (`scripts/check-test-wallclock.sh`).
- The render thread never blocks: reads and writes of the fork's file go through `smol::unblock`
  or a background task.
- The code builds on every platform. Jan's target is macOS Apple Silicon only.
- Gates: `cargo fmt --check`, clippy `--workspace --all-targets --locked -D warnings`, nextest
  `--profile ci` with `ZTS_STATE_DIR="$(mktemp -d)"`, and the wallclock check. This Mac has no
  Xcode, so builds use `--features gpui_platform/runtime_shaders` (FORK.md, "Dev build").
- Commits in upstream style (`feat(sidebar): …`), with no AI attribution and no Co-authored-by.
- Development never touches `~/.paneflow` or the live app. Manual checks use
  `PANEFLOW_HOME=~/.paneflow-fork-dev`.

## How it works today (v0.20.0 plus the dots fork)

- **`+`** — `sidebar/workspace_row.rs` (`open_new_tab`) and, in the "Group by: Status" view,
  `sidebar/status_groups.rs` (`open_new_tab_in`) both call `open_pane_palette`. That opens a
  palette tab (`app/pane_palette.rs`) listing Terminal (selected), then `AgentLaunch::visible`
  (Claude Code among them), then the workspace's custom buttons, plus a branch chooser.
  `pane_palette_launch` builds a `SurfaceLaunch` from the chosen `Preset` and calls
  `open_tab_with_surface`. The `new_tab` action (⌘⌥T, `workspace_ops/tab.rs` `handle_new_tab`)
  and the tab menu's NewBranch open the same palette. Note: `status_groups.rs` is deleted on
  upstream `main` (968ac47a). The next rebase must move that hook.
- **Restore** — each `TerminalView` records its conversation (`AgentSessionRef`: runtime, id,
  cwd) from the agent's SessionStart hook. It is saved per surface in `session.json`
  (`agent_session`) and forgotten when the agent ends or the live pane returns to its prompt.
  On startup (`app/session.rs`), `restore_agent_session` marks a pane `AwaitingHost`, and then
  (`terminal/view/conversation.rs`):
  - **The host still has the session** ("Keep sessions running"): restore is cancelled, since the
    agent is assumed still running.
  - **The host lost it:**
    1. The folder is checked, and a missing one gets the `FolderMissing` banner.
    2. A fresh shell opens in the folder, and PaneFlow waits for it to settle (`SettleClock`).
    3. The pane reaches `Ready` and emits `ConversationReady`.
    4. `app/conversation_restore.rs` queues the pane, and `drain_conversation_restore` calls
       `write_conversation_resume` 250 ms apart. That types e.g. `claude --resume <id>` and arms
       the 15 s failure watch.

  Other safeties:
  - Duplicate conversations resume in the first pane only.
  - Several panes continuing in one folder get an offer instead.
  - Input already typed turns the resume into an offer.
- **Dots** — the worker attaches `fork_dot` to a Claude session only while its lifecycle is
  running and its foreground runtime is claude-code (ruling R13). Without a running Claude there
  is no dot.
  - **The state files** are `$ZTS_STATE_DIR` or `$TMPDIR/zed-thread-status`, written by Jan's
    `~/.claude/hooks/zed-thread-status/status.sh`. They can be cleared on reboot. `status.sh` has
    no SessionEnd handling, and on a SessionStart with source `resume` it writes `new`.
  - **Where the dot is drawn:** `sidebar/fork_dot.rs` (`render_dot`, a 7 px circle) through the
    hook points in `lane.rs`, `agents_section.rs`, `status_groups.rs`, `meta.rs`, `mod.rs` and
    `space_switcher.rs`.
- **Agents section** — its rows come from `workspace.agent_sessions`, i.e. agents running now.
  A pane waiting to resume has none.

## Approaches

**Resume on open**

1. **Hold back only the typed resume** — chosen by Jan. Upstream's restore runs as today up to
   `Ready`. The fork withholds `write_conversation_resume` until the pane's tab is shown, and keeps
   its own list of waiting panes in `~/.paneflow` so waiting survives a later "Keep sessions
   running" restart.
   - Costs: an idle shell per waiting pane, and about four hook points.
   - Keeps: every upstream safety.
2. Don't start the pane until its tab is shown — rejected. It needs a new "not started" pane state
   that the sidebar, `paneflow ps`, `session.json` and the host all have to tolerate. That means
   more hook points across more files, and Claude appears later after the click.
3. The fork's own resume with upstream's turned off — rejected. It copies upstream's safety
   checks and fights them on every rebase.

**How a status looks** (mockups shown to Jan in the browser)

- **A. A coloured pill with a word** — chosen by Jan.
  - Live: a filled pill.
  - Remembered: an outlined pill.
  - Interrupted work: a blue outline with "⚠ Stopped".
  - A folded project: its most urgent pill with a count.
- B. A 10 px dot with a word, no pill — not chosen. It is quieter.
- C. A pill plus a coloured bar on the row's edge, with a tint for 🟡/🔴 rows — not chosen. It is
  the loudest.

**`+`** — one sensible way: launch the palette's Claude Code entry directly.

## Decided

### 1. `+` starts Claude Code

- Both `+` buttons (the project row's, and the "Group by: Status" view's) open a new tab in that
  workspace running Claude Code. They use exactly what choosing Claude Code in the picker would
  give: the same `Preset` from `AgentLaunch::visible`, with its command, launch flags from
  Settings > Agents, env, profile and title, through `open_tab_with_surface` (Jan; same flags is
  my call).
- The tab opens in the workspace's folder, with no branch checkout. The branch chooser stays in
  the picker.
- If Claude Code isn't among the visible agents or `ensure_launchable` fails, `+` opens the picker
  as today and shows the reason in it *(my call)*.
- The tab limit behaves as today: a toast.
- ⌘⌥T and the tab menu's "New branch" keep opening the picker (Jan).

### 2. Resume on open

- **What "opened" means.** A tab is opened when it becomes the active tab of the workspace on
  screen *(my call)*. That covers:
  - the restored active tab at startup;
  - a click on the tab, a keyboard switch, or the command palette;
  - switching to a workspace, which shows its active tab;
  - focusing it through IPC or the CLI.
- **On open, every waiting pane in the tab resumes** with upstream's 250 ms spacing. Upstream's
  checks still apply at that moment (Jan):
  - a duplicate conversation resumes in one pane only;
  - a shared folder gets an offer;
  - typed input gets an offer;
  - the failure watch runs.
- **A tab that is never opened never starts its agent.** Its shell waits at the prompt in the
  recorded folder (Jan).
- **Waiting survives later restarts** of both kinds. After "Keep sessions running", a waiting
  pane reattaches to its kept shell and is still waiting: the fork's list overrides upstream's
  "the host still has it" cancel. After "Stop everything", it goes through upstream's lost-host
  path again and waits again.
- **A pane leaves the list** when:
  - its resume is typed or offered;
  - its pane or tab closes;
  - its conversation is forgotten, for a missing folder or because the agent started and ended
    normally;
  - its resume fails.
- **It covers every runtime upstream resumes:** Claude Code, Codex and fx *(my call: one
  mechanism)*.
- **With `restore_conversations: false`**, nothing waits and nothing resumes, as upstream.

### 3. Remembered status

- **Saving.** The fork saves each conversation's last live dot, keyed by its session id, in its
  own file in `~/.paneflow`. It is written when the dot changes, off the render thread (Jan).
- **Showing.**
  - A pane that is waiting to resume shows its saved status as an outlined badge (part 4).
  - It keeps showing until its agent runs again. Then the live dot takes over: ⚪ from
    `status.sh` right after the resume, then whatever Claude does (Jan).
  - Only waiting panes show a remembered status. With restore off, nothing is shown *(my call)*.
- **Interrupted work.**
  - A saved 🔵 working shows as a blue outlined pill reading "⚠ Stopped" (Jan).
  - A saved 🟣 background gets the same treatment in purple *(my call: its work was cut off
    too)*.
- **Tooltips** *(my call for the wording)*:
  - "Done before the restart; resumes when you open this tab", with the state's word.
  - "Was working when PaneFlow stopped; resumes when you open this tab" for Stopped.
- **Ranking.** Remembered statuses rank in the same urgency order as live ones on tab rows,
  folded project rows, in the status groups and in the Agents section, so 🟡/🔴/🟢 tabs still
  rise to the top (approved by Jan). Stopped ranks as the 🔵 or 🟣 it was *(my call)*.
- **No notifications.** A remembered status never sends one (Jan).
- **The Agents section lists waiting conversations** (Jan).
  - Each is a row with its remembered badge, in the same place a running agent of that tab would
    take.
  - Clicking the row opens its tab, which resumes it.
  - The row becomes an ordinary running-agent row once the agent runs.
  - It is built as the last step of the plan, so it can be dropped without touching the rest
    *(my call)*.

### 4. Badges

- **Shape.** Everywhere the fork draws a dot, it draws a pill instead: about 18 px high, an 11 px
  semi-bold word, and a 6 px dot inside, in the state's colour.
  - Live: the word in the state colour on a tint of it (about 16–20 %).
  - Remembered: a 1 px outline in the state colour, transparent fill, and a ring instead of the
    dot.
  - Stopped: the outline with "⚠" in place of the dot.

  Mockup values are guidance; DESIGN.md's component contracts and contrast rules win.
- **Words** *(my call; the dots design's tooltips, shortened)*: Working · Needs you · Done ·
  Background · Error · Idle (for ⚪ new) · Stopped.
- **A folded project row** shows its most urgent pill with a count when several sessions share
  that state, e.g. "Error · 2" (Jan via mockup A). An expanded project row shows nothing, its tabs
  carry the pills (ruling R18, unchanged).
- **Tight spots.** Where a row is too tight for a word (likely `space_switcher.rs`), the builder may
  draw a 10 px dot instead (a ring when remembered, ⚠ when stopped), keeping the tooltip.
- **Themes and colours.** Light and dark use the dots' palettes and outline rules
  (`fork_dot.rs` `dot_ink`). The word may need a lighter shade than the fill for contrast on dark.
- **Everything else stays as the dots design has it:** the tooltip, aria label and
  `debug_selector` (`fork-dot-<wire>`, extended for remembered/stopped).

## Left to the builder

- The fork's file: its name under `~/.paneflow`, its format, and its key. A pane's host session
  id changes when the lost-host path opens a fresh shell; the conversation id doesn't.
- Where the hold sits in `conversation_restore.rs` (the queue must not stall behind a waiting
  pane) and which tab-activation path triggers the release.
- How the remembered status reaches the sidebar (an `AgentSession`-like value, or a lookup by
  surface), and how it joins `fork_dot.rs`'s `pick`/`summary`.
- How a waiting conversation becomes an Agents section row without a running agent behind it
  (`agents_section.rs` `agent_rows` reads `workspace.agent_sessions`).
- Exact pill metrics within DESIGN.md, and tests for each part.
- FORK.md updates: the hook-point table, the switch-over's check list, and the manual check for
  this work (restart with "Stop everything", then with "Keep sessions running", then open tabs).

## Addendum: the status after a resume (2026-12-19, after Jan's first check)

**What Jan saw.** A tab that showed "Needs you" before a "Stop everything" restart showed ⚪ Idle
after it.
- The tab was on screen at startup, so PaneFlow resumed it at once, as designed.
- Claude's resume fires SessionStart, and `status.sh` resets a resumed session to `new` (line 154:
  "A new, resumed or cleared session: nothing waits any more").
- The worker then saved `new` over the saved `waiting`.

Idle is true of Claude: the pending question died with the old process, and a resumed Claude waits
at an empty prompt. But Jan loses what he needs to see, which is that this conversation was
waiting on him.

**Decided (Jan picked option 2 of three).** After PaneFlow types a conversation's resume, the tab
keeps its earlier status as an outlined badge until Claude does something new. Then the live badge
takes over.
- **Which tabs.** Every tab PaneFlow types a resume into, including the tab on screen at startup,
  which is never held. This applies to Claude only, and only when the saved status is Needs you,
  Error, Done, Working or Background. A saved Idle, or no saved status, shows the live badge at
  once.
- **Until when.** The outlined badge stays while Claude's live status is still the resume's `new`
  or has no status yet. Any other live status ends it, as do a failed resume, an offered resume, a
  changed conversation, a closed tab, or Claude exiting without acting.
- **Across restarts** *(my call, revising what I first told Jan)*. The worker stays unchanged. A
  rule like "a `new` never overwrites a saved status" would be wrong, because `status.sh` also
  writes `new` when Jan interrupts Claude with Esc, and on an idle prompt after an interrupted
  turn. A saved Working would then come back as "⚠ Stopped" after an ordinary interrupt.
  - The app carries the status instead. When PaneFlow types a resume, it records the conversation
    id and the status it carried in `<home>/fork/carried.json`.
  - At the next startup, a carried status stands in for a saved Idle or a missing status of that
    conversation.
  - The record is dropped when the badge ends.
  - So a resumed tab that Jan leaves alone keeps its status across several restarts in a row, and
    an interrupt still reads as Idle.
- **Looks and rank.** The badge looks and ranks like the other remembered badges, with the same
  words ("Stopped" for working and background). It sends no notifications.
- **Tooltips after the resume** *(my call)*:
  - Needs you: "Needed you before the restart; the question was lost, so ask again"
  - Error: "Error before the restart; resumed and waiting for your next message"
  - Done: "Done before the restart; resumed and waiting for your next message"
  - Working: "Was working when PaneFlow stopped; resumed, tell Claude to continue"
  - Background: "Was running a background task when PaneFlow stopped; resumed, tell Claude to continue"

**Not chosen.**
- Option 1 left the live Idle as it is.
- Option 3 changed `status.sh` to keep the old status on resume, which would also show a "Working"
  that isn't running, in Zed and in the dots.
