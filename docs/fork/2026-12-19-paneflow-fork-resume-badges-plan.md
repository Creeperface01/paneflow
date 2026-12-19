# PaneFlow fork: Claude on `+`, resume on open, remembered status, status badges — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In Jan's PaneFlow fork:
- `+` starts Claude Code;
- a tab's conversation resumes only when the tab is opened;
- a waiting tab shows its session's last status;
- every Claude status is a coloured badge instead of a 7 px dot.

**Architecture:**
- **The worker** (`paneflow-serve`) saves each Claude session's last dot to `<home>/fork/last-dots.json`, using a new `paneflow-fork` module.
- **The window** (`src-app`) holds back upstream's typed resume until the pane's tab is shown. It keeps the held conversations in `<home>/fork/waiting.json`, so they stay held across any later restart.
- **The sidebar.** Every held pane gets a remembered `AgentSession` in a fork map on its `Workspace`. The sidebar's readers chain that map after the live sessions.
- **The `+` button** goes through the palette's own launch path with the Claude Code entry preselected, so failures land in the palette.

**Tech Stack:** Rust 1.98.0 (`rust-toolchain.toml`), GPUI (pinned Zed rev), `serde`/`serde_json`, `smol`, `cargo-nextest`.

**Spec:** `docs/fork/2026-12-19-paneflow-fork-resume-badges-design.md`. It builds on
`docs/fork/2026-12-18-paneflow-fork-dots-design.md` and `FORK.md`.

## Global Constraints

- Branch `fork` in `~/github/paneflow`, base tag v0.20.0. Push over SSH:
  `git push git@github.com:Creeperface01/paneflow.git fork:refs/heads/fork`.
- **Fork logic lives in fork-owned files:** `crates/paneflow-fork/`,
  `src-app/src/app/sidebar/fork_dot.rs`, and new files named `fork_*.rs`. That means
  `src-app/src/app/fork_claude_tab.rs`, `src-app/src/app/fork_resume.rs` and
  `crates/paneflow-fork/src/last_dots.rs`. Every change to an upstream file is a small hook point,
  added to FORK.md's table (File | Function | Why) in the task that makes it.
- **Code rules.** No comments in Rust, shell or configuration. Nothing declared after `mod tests`.
  No `elapsed()`-vs-`Duration` assertions in tests.
- **The render thread never blocks.** Fork file reads happen only in the bootstrap path, next to
  `load_session`. Every later write goes through `smol::unblock`, or the worker's own writer thread.
- **Commits** use upstream style (`feat(sidebar): …`), with no `Co-Authored-By` and no AI
  attribution.
- **Gate for every task**, run outside the sandbox, from the repo root:
  ```
  cargo fmt --check
  cargo clippy --workspace --exclude paneflow-app --all-targets --locked -- -D warnings
  cargo clippy -p paneflow-app --all-targets --locked --features gpui_platform/runtime_shaders -- -D warnings
  ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run --workspace --exclude paneflow-app --locked --profile ci
  ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run -p paneflow-app --locked --profile ci --features gpui_platform/runtime_shaders
  bash scripts/check-test-wallclock.sh
  ```
- **Urgency**, most urgent first: 🟡 waiting > 🔴 error > 🔵 working > 🟣 background > 🟢 done > ⚪ new.
- **Badge words:** Waiting "Needs you", Error "Error", Working "Working", Background
  "Background", Done "Done", New "Idle". A remembered Working or Background says "Stopped".
- **Remembered tooltips (exact copy):**
  - Waiting: `Needed you before the restart; resumes when you open this tab`
  - Error: `Error before the restart; resumes when you open this tab`
  - Done: `Done before the restart; resumes when you open this tab`
  - New: `Idle before the restart; resumes when you open this tab`
  - Working: `Was working when PaneFlow stopped; resumes when you open this tab`
  - Background: `Was running a background task when PaneFlow stopped; resumes when you open this tab`
  - Live badges keep `Dot::tooltip()`.
- **Badge geometry** is upstream's status badge (DESIGN.md "Status sits at the trailing edge…"):
  - 18 px high, 6 px horizontal padding, a radius-6 squircle;
  - `BODY` text, Medium;
  - fill = the state colour at 0.16 (dark) or 0.08 (light).

  Inside it, before the word, with a 4 px gap: a 6 px dot when live, a 6 px ring with a 1.5 px
  stroke when remembered, and the `⚠` glyph when stopped. A remembered badge has no fill and a
  1 px outline in the state colour. With a count above 1 the label reads `<word> · <count>`.
- **Never touch `~/.paneflow` or the running app during development.** Manual runs use
  `PANEFLOW_HOME=~/.paneflow-fork-dev`.

## Review Focus

1. **Opening a tab in the first seconds after startup**, before its pane has settled. It must
   still resume once the pane is ready, with no stall and no lost resume (Task 4, manual check
   step in Task 7).
2. **"Keep sessions running", then later "Stop everything".** A tab never opened stays waiting
   through both restarts and keeps its remembered badge (Task 4 reattach test, Task 7 check).
3. **Closing a waiting tab.** Its conversation must not resume later, and it leaves
   `waiting.json` (Task 4 test `a_surface_that_is_gone_drops_its_conversation`).
4. **`agents.restore_conversations: false`.** Nothing is held, nothing resumes and no remembered
   badge shows (Task 4 test `a_disabled_restore_never_rearms_on_reattach`).
5. **A narrow sidebar with long tab titles.** The badge stays whole and the title truncates
   (Task 2 relies on `sidebar_title_with_trailing`; checked by hand in Task 7).

---

### Task 1: `+` starts Claude Code

**Files:**
- Create: `src-app/src/app/fork_claude_tab.rs`
- Modify (hook): `src-app/src/app/mod.rs`, adding `pub(crate) mod fork_claude_tab;`
- Modify (hook): `src-app/src/app/sidebar/workspace_row.rs`. The `open_new_tab` listener
  calls `this.open_claude_tab(idx, window, cx)` instead of `open_pane_palette`.
- Modify (hook): `src-app/src/app/sidebar/status_groups.rs`. In `open_new_tab_in`, the same
  swap.
- Modify (hook): `src-app/src/app/pane_palette.rs`. `pane_palette_set_error` becomes
  `pub(crate)`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Produces: `pub(crate) fn claude_preset_index(presets: &[Preset]) -> Option<usize>`.
- Produces: `impl PaneFlowApp { pub(crate) fn open_claude_tab(&mut self, ws_idx: usize, window: &mut Window, cx: &mut Context<Self>) }`.
- Produces: `pub(crate) const CLAUDE_HIDDEN: &str = "Claude Code is hidden in Settings > Agents";`

- [ ] **Step 1: Write the failing tests** in `fork_claude_tab.rs`. Build `Preset`s directly,
  using `PresetSource::Shell` and `PresetSource::Agent(AgentLaunch::Builtin(..))`:
  - `the_builtin_claude_entry_is_picked`: [Terminal, Builtin(Codex), Builtin(ClaudeCode)] →
    `Some(2)`.
  - `the_builtin_entry_wins_over_a_suggested_preset`: put a `Preset`/`Profile` launch for
    ClaudeCode before the Builtin one. Expect the Builtin's index.
  - `another_claude_entry_is_used_when_the_builtin_is_hidden`: only a non-Builtin ClaudeCode
    launch → its index.
  - `no_claude_entry_gives_none`.
- [ ] **Step 2: Run them to see them fail.**
  `cargo nextest run -p paneflow-app --locked --features gpui_platform/runtime_shaders -E 'test(/fork_claude_tab/)'`.
  Expected: they fail to compile, because `claude_preset_index` isn't defined yet.
- [ ] **Step 3: Implement.**
  - `claude_preset_index` prefers `AgentLaunch::Builtin(TerminalAgent::ClaudeCode)`. Otherwise
    it takes the first `Agent` preset whose `agent()` is ClaudeCode.
  - `open_claude_tab` calls `open_pane_palette(ws_idx, window, cx)` and returns if
    `self.pane_palette` is `None` (the tab limit). It looks the index up in
    `self.pane_palette_presets(ws_idx)`:
    - `Some(idx)` → `pane_palette_launch(idx, window, cx)`. That path already shows "not
      installed" and tmux errors in the palette.
    - `None` → `pane_palette_set_error(CLAUDE_HIDDEN, cx)`.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(sidebar): start Claude Code from the project row's plus`

### Task 2: Status badges instead of dots

**Files:**
- Modify: `src-app/src/app/sidebar/fork_dot.rs`, which holds all badge logic and drawing.
- Modify (hook): `src-app/src/app/sidebar/lane.rs`. The `STATUS_BADGE_*` constants become
  `pub(super)`. `render_lane` calls `fork_dot::render_badge`.
- Modify (hook): `src-app/src/app/sidebar/agents_section.rs`:
  - `AgentRow.fork` becomes `Option<fork_dot::Badge>`;
  - `agent_rows` sets `fork: super::fork_dot::Badge::of_session(session)`;
  - `render_agent_status` calls `render_badge`.
- Modify (hook): `src-app/src/app/sidebar/meta.rs`. `sidebar_agent_summary` pushes
  `super::fork_dot::Ranked::of(session, rank)`.
- Modify: the existing fork tests that build `ForkMark { dot, idle }` or compare `AgentRow.fork`
  with a `Dot`. They are in `meta.rs`, `status_groups.rs` and `agents_section.rs`, and move to
  the new shapes.
- Modify: `FORK.md`

**Interfaces:**
- Produces (all `pub(super)` in `fork_dot.rs`):
  - `struct Badge { dot: Dot, remembered: bool }`, with `fn live(Dot)`, `fn remembered(Dot)`,
    `fn of_session(&AgentSession) -> Option<Badge>` (live only for now; Task 5 reads
    `fork_remembered`), `fn stopped(self) -> bool`, `fn word(self) -> &'static str` and
    `fn tooltip(self) -> &'static str`.
  - `enum BadgeGlyph { Dot, Ring, Warning }` and `fn glyph(self) -> BadgeGlyph`.
  - `fn selector(self) -> String`: `fork-dot-<wire>` live, `fork-dot-<wire>-remembered`,
    `fork-dot-<wire>-stopped`.
  - `fn badge_label(badge: Badge, count: usize) -> String`.
  - `struct BadgeInk { text: Hsla, fill: Option<Hsla>, outline: Option<Hsla> }` and
    `fn badge_ink(badge: Badge, ui: UiColors) -> BadgeInk`.
  - `fn render_badge(badge: Badge, count: usize, row_key: &str, ui: UiColors) -> AnyElement`,
    which replaces `render_dot`.
  - `struct Ranked { dot: Option<Dot>, rank: AgentRank, tool: TerminalAgent, remembered: bool }`,
    with `fn of(&AgentSession, AgentRank) -> Ranked`.
  - `fn summary(&[Ranked], usize) -> Option<Option<SidebarAgentSummary>>`.
  - `ForkMark { badge: Badge, idle: bool }`.
  - `fn lane_dot(Lane) -> Option<(Badge, usize)>`.

- [ ] **Step 1: Write the failing tests** in `fork_dot.rs`, adapting the existing ones to the new
  types:
  - `every_badge_has_its_word`: the Global Constraints table, plus remembered Working/Background
    → "Stopped".
  - `only_a_remembered_working_or_background_badge_is_stopped`.
  - `remembered_badges_explain_the_restart_in_their_tooltip`: the six exact strings. Live badges
    equal `Dot::tooltip()`.
  - `a_badge_label_carries_the_count_after_a_middle_dot`: (Error, 2) → `"Error · 2"`, and
    (Done, 1) → `"Done"`.
  - `live_badges_fill_and_remembered_badges_outline`:
    - dark live Done → fill `Some(DONE_DARK at 0.16)`, outline `None`;
    - light live Done → fill at 0.08;
    - remembered → fill `None`, outline `Some(text)`.
  - `glyphs_follow_live_remembered_and_stopped`: Dot, Ring, Warning.
  - `pick_prefers_a_live_dot_over_a_remembered_one_of_the_same_level`. The urgency key gains
    `!remembered` after `is_dot`.
  - `the_summary_mark_carries_the_winners_remembered_flag`.
- [ ] **Step 2: Run them to see them fail** (`-E 'test(/fork_dot/)'`).
- [ ] **Step 3: Implement** the interfaces above, then switch every call site.
  - `render_badge` builds on `crate::ui_primitives::squircle_skin` with the reused `STATUS_BADGE_*`
    values. The outline uses the squircle stroke primitives (`squircle_stroke_path`).
  - It keeps the `aria_label`, the delayed tooltip, and `mt(sidebar_glyph_top(STATUS_BADGE_HEIGHT))`
    like `render_status_badge`.
  - The colour comes from the existing `dot_ink`: text = `DotInk::text()`, fill/outline from that
    colour.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(sidebar): draw fork statuses as badges`

### Task 3: The worker saves each session's last dot

**Files:**
- Create: `crates/paneflow-fork/src/last_dots.rs`
- Modify: `crates/paneflow-fork/src/lib.rs` (re-exports) and `crates/paneflow-fork/Cargo.toml`
  (`serde_json.workspace = true`). Commit the `Cargo.lock` change.
- Modify (hook): `crates/paneflow-serve/src/state.rs`. In `SessionEntry::follow_fork_dot`, after
  `self.fork.follow(..)`, when both the provider session id and `self.fork.dot()` are `Some`, call
  `paneflow_fork::note_last_dot(id, dot)`.
- Modify (hook): `crates/paneflow-serve/src/worker.rs`. After `state.set_fork_dir(..)`, add
  `paneflow_fork::spawn_last_dots_writer(paneflow_fork::last_dots_path_in(home))`.
- Modify: `FORK.md`

**Interfaces:**
- Produces:
  - `pub struct LastDots` (interior `Mutex`), with:
    - `fn new() -> Self`;
    - `fn note(&self, session_id: &str, dot: Dot, at_ms: u64) -> bool` (true only when the dot
      changed);
    - `fn get(&self, session_id: &str) -> Option<Dot>`;
    - `fn encode(&self) -> String`;
    - `fn decode(text: &str) -> LastDots`.
  - `pub const LAST_DOTS_CAP: usize = 1000`. Past the cap, the oldest `at_ms` goes.
  - `pub fn last_dots_path_in(home: &Path) -> PathBuf`, which returns `home/fork/last-dots.json`.
  - `pub fn read_last_dots(path: &Path) -> HashMap<String, Dot>`. A missing or corrupt file is
    empty, and unknown words are skipped.
  - `pub fn write_last_dots(path: &Path, dots: &LastDots) -> io::Result<()>`. It creates `fork/`,
    writes a temp file and renames it into place.
  - The process-wide instance: `pub fn note_last_dot(session_id: &str, dot: Dot)`,
    `pub fn last_dot(session_id: &str) -> Option<Dot>`, and
    `pub fn spawn_last_dots_writer(path: PathBuf)`.
    - `spawn_last_dots_writer` seeds the global from the file once. Later calls in the same
      process do nothing.
    - The writer thread writes within about 200 ms of a change and logs write errors without
      stopping.
- File format: `{"version":1,"dots":{"<session id>":{"dot":"done","at_ms":1797669398537}}}`,
  with `dot` a `Dot::wire()` word.

- [ ] **Step 1: Write the failing tests.**
  - `last_dots.rs`:
    - `noting_the_same_dot_twice_changes_nothing`;
    - `the_oldest_session_goes_past_the_cap`;
    - `last_dots_round_trip_through_the_file` (tempdir, creating `fork/`);
    - `a_missing_or_corrupt_file_reads_as_empty`;
    - `an_unknown_word_is_skipped`.
  - `state.rs`:
    - `a_followed_dot_becomes_the_sessions_last_dot`, using a unique session id with the existing
      fork-dir fixtures: a `done` file → `paneflow_fork::last_dot(id) == Some(Dot::Done)`;
    - `a_dot_cleared_when_claude_leaves_keeps_the_last_one`: lifecycle ends → `last_dot` still
      `Done`.
- [ ] **Step 2: Run them to see them fail.**
  `ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run -p paneflow-fork -p paneflow-serve --locked -E 'test(/last_dot/)'`.
- [ ] **Step 3: Implement** the interfaces and the two hooks. Run one unlocked `cargo build -p
  paneflow-fork` to update `Cargo.lock`.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): save each Claude session's last dot`

### Task 4: Resume a conversation when its tab is opened

**Files:**
- Create: `src-app/src/app/fork_resume.rs`
- Modify (hook): `src-app/src/app/mod.rs`, adding `pub(crate) mod fork_resume;`
- Modify (hook): `src-app/src/app/bootstrap.rs`:
  1. before `Self::load_session()`:
     `cx.set_global(crate::app::fork_resume::ForkResume::load(paneflow_home::paneflow_home().as_deref()))`;
  2. the `observe_self` closure also calls `this.fork_release_shown(cx)`;
  3. after `app.plan_conversation_restore(cx)`: `app.fork_prune_waiting(cx)`.
- Modify (hook): `src-app/src/app/conversation_restore.rs`. In `drain_conversation_restore`'s
  `DrainStep::Write` arm, first `if self.fork_hold_conversation(surface, &terminal, cx) {
  self.conversation_restore.pop(None); continue; }`. Here `surface` is the queue's front id. After the resume is written or the live owner
  is marked, call `self.fork_conversation_resumed(&terminal, cx)`.
- Modify (hook): `src-app/src/terminal/view/conversation.rs`. In `conversation_host_attached`, the
  `AwaitingHost` arm moves to `Settling` and calls `spawn_resume_settle(cx)` when
  `crate::app::fork_resume::is_waiting(self.agent_session(), cx)`. Otherwise it clears the restore
  as today.
- Modify: `FORK.md`

**Interfaces:**
- Consumes: `paneflow_fork::{read_last_dots, last_dots_path_in, Dot}` (Task 3).
- Produces:
  - `pub(crate) struct ForkResume`, a `gpui::Global` holding the waiting `Vec<AgentSessionRef>`,
    the parked `HashMap<u64, AgentSessionRef>`, the `waiting.json` path, and the startup
    `last_dots: HashMap<String, Dot>`.
  - Its methods:
    - `fn load(home: Option<&Path>) -> Self`;
    - `fn is_waiting(&self, &AgentSessionRef) -> bool`;
    - `fn park(&mut self, surface: u64, AgentSessionRef) -> bool`;
    - `fn take_shown(&mut self, shown: impl Fn(u64) -> bool) -> Vec<u64>`;
    - `fn resumed(&mut self, &AgentSessionRef) -> bool`;
    - `fn drop_gone(&mut self, alive: impl Fn(u64) -> bool) -> bool`;
    - `fn retain_recorded(&mut self, &[AgentSessionRef]) -> bool`;
    - `fn last_dot(&self, id: &str) -> Option<Dot>`.

    Each `bool` means "`waiting.json` must be rewritten".
  - `pub(crate) fn waiting_path_in(home: &Path) -> PathBuf`, which returns `home/fork/waiting.json`.
  - `pub(crate) fn read_waiting(path: &Path) -> Vec<AgentSessionRef>` (missing or corrupt → empty)
    and `pub(crate) fn encode_waiting(&[AgentSessionRef]) -> String`. The file is a JSON array of
    `AgentSessionRef`.
  - `pub(crate) fn is_waiting(recorded: Option<&AgentSessionRef>, cx: &App) -> bool`, which reads
    the global.
  - `pub(crate) fn tab_is_shown(workspaces: &[Workspace], shown: Option<usize>, surface: u64, cx: &App) -> bool`.
    It uses `sync_terminal_visibility`'s pane rule (the shown workspace's active tab, or a
    detached pane), ignoring which stacked surface is in front.
  - `impl PaneFlowApp`:
    - `fn fork_hold_conversation(&mut self, surface: u64, terminal: &Entity<TerminalView>, cx) -> bool`;
    - `fn fork_conversation_resumed(&mut self, terminal: &Entity<TerminalView>, cx)`;
    - `fn fork_release_shown(&mut self, cx)`;
    - `fn fork_prune_waiting(&mut self, cx)`.

    Persisting goes through `smol::unblock` (temp file + rename).
  - `fork_release_shown` returns at once when nothing is parked. It drops gone surfaces, enqueues
    the shown ones with `conversation_restore.enqueue`, and calls `drain_conversation_restore`
    through `cx.defer`.

- [ ] **Step 1: Write the failing tests.**
  - `fork_resume.rs`:
    - `waiting_file_round_trips`;
    - `a_missing_or_corrupt_waiting_file_reads_as_empty`;
    - `parking_records_the_conversation_once`;
    - `a_shown_surface_is_released_but_stays_waiting_until_resumed`;
    - `resuming_forgets_the_conversation`;
    - `a_surface_that_is_gone_drops_its_conversation`;
    - `startup_keeps_only_conversations_a_restored_pane_still_records`;
    - `tab_is_shown_follows_the_active_tab_of_the_shown_workspace`, a gpui test built like
      `tab.rs`'s `only_the_front_surface_of_the_shown_tab_publishes_at_full_rate`.
  - `conversation.rs` (gpui, its `view`/`recorded` helpers):
    - `a_reattached_pane_whose_conversation_waits_still_resumes`: set the `ForkResume` global with
      the recorded ref waiting, then `restore_agent_session(.., true)`, then
      `conversation_host_attached` → `conversation_restore_pending()` stays true;
    - `a_disabled_restore_never_rearms_on_reattach`: the same, with `restore_agent_session(.., false)`
      → not pending.
- [ ] **Step 2: Run them to see them fail** (`-E 'test(/fork_resume|reattached|disabled_restore/)'`).
- [ ] **Step 3: Implement** `fork_resume.rs` and the four hooks.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): resume a conversation when its tab is opened`

### Task 5: Remembered status on tab and project rows

**Files:**
- Modify: `src-app/src/app/fork_resume.rs`.
  - Parking adds a remembered session to the pane's workspace (`fork_waiting`).
  - The entry stays after the resume is typed, so the badge shows until Claude runs.
    `fork_release_shown`'s pass removes it when:
    - its surface has a live session in `agent_sessions`;
    - the pane shows `ConversationBanner::ResumeFailed` or `FolderMissing`;
    - the pane's `agent_session()` no longer equals the recorded ref;
    - or the surface is gone.
  - That pass also runs while nothing is parked, so its early return checks both the parked map
    and every `fork_waiting` being empty.
- Modify: `src-app/src/app/sidebar/fork_dot.rs`. `Badge::of_session` and `Ranked::of` read
  `fork_remembered`, and `remembered_rank` is added.
- Modify (hook): `src-app/src/ai_types.rs`. `AgentSession` gets `pub fork_remembered: bool`,
  `false` in `new`.
- Modify (hook): `src-app/src/workspace/mod.rs`. `Workspace` gets
  `pub fork_waiting: HashMap<u32, AgentSession>`, empty in its constructor.
- Modify (hook): `src-app/src/app/sidebar/agents.rs`. The first line of `AgentRank::of` is `if
  session.fork_remembered { return super::fork_dot::remembered_rank(session.fork_dot); }`.
- Modify (hook): `src-app/src/app/sidebar/meta.rs`. `tab_row_agent_summary` and
  `folder_row_agent_summary` read `crate::app::fork_resume::sidebar_sessions(workspace)` instead
  of `workspace.agent_sessions.values()`.
- Modify: `FORK.md`

**Interfaces:**
- Consumes: `ForkResume::last_dot`, `park`, `resumed`, `drop_gone` (Task 4), and `Badge`/`Ranked`
  (Task 2).
- Produces:
  - `pub(crate) const FORK_WAITING_KEY_BAND: u32 = 0x4000_0000` and
    `pub(crate) fn fork_waiting_key(surface_id: u64) -> u32`, with the same shape as
    `surface_session_key`.
  - `pub(crate) fn remembered_session(recorded: &AgentSessionRef, dot: Option<Dot>, surface_id: u64) -> Option<AgentSession>`.
    It returns `None` unless the runtime is Claude Code. Otherwise it gives
    `AgentSession::new(ClaudeCode, Finished)` with `surface_id`,
    `fork_dot = Some(dot.unwrap_or(Dot::New))` and `fork_remembered = true`.
  - `pub(crate) fn sidebar_sessions(ws: &Workspace) -> impl Iterator<Item = &AgentSession>`. It
    yields the live sessions, then the remembered ones whose surface has no live session.
  - `pub(super) fn remembered_rank(dot: Option<Dot>) -> AgentRank`, in `fork_dot.rs`:
    Waiting→Blocked, Error→Errored, Done→Done, Working|Background→Working, New→Idle,
    None→NoStatus.

- [ ] **Step 1: Write the failing tests.**
  - `fork_resume.rs`:
    - `a_remembered_session_exists_only_for_claude_and_falls_back_to_idle`;
    - `parking_puts_the_session_in_fork_waiting_never_in_agent_sessions`;
    - `a_live_session_on_the_same_surface_hides_the_remembered_one`;
    - `a_remembered_entry_outlives_the_typed_resume_until_claude_runs`: resumed but no live
      session → still yielded; then a live session on that surface → no longer yielded, and the
      next prune removes it.
  - `fork_dot.rs`:
    - `remembered_sessions_rank_by_their_dot` (the table above);
    - `a_tab_row_shows_the_remembered_badge_of_its_waiting_pane`: a `Workspace` whose
      `fork_waiting` holds a remembered Done for surface 7, with `tab_row_agent_summary(Shown, ws,
      {7})` → state Done and mark badge `remembered(Done)`;
    - `a_folded_project_ranks_a_remembered_waiting_over_a_live_done`.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(sidebar): show a waiting tab's last status`

### Task 6: The Agents section lists waiting conversations

This is the last product step. It can be dropped without touching Tasks 1–5.

**Files:**
- Modify: `src-app/src/app/fork_resume.rs`
- Modify (hook): `src-app/src/app/sidebar/agents.rs`, in `agent_candidates`:
  - the `workspace.agent_sessions.is_empty()` skip uses
    `crate::app::fork_resume::has_sidebar_sessions(workspace)`;
  - the session loop iterates `crate::app::fork_resume::keyed_sidebar_sessions(workspace)`.
- Modify (hook): `src-app/src/app/sidebar/agents_section.rs`. In `agent_rows`, the lookup
  `workspace.agent_sessions.get(&candidate.session_key)` becomes
  `crate::app::fork_resume::sidebar_session(workspace, candidate.session_key)`.
- Modify: `FORK.md`

**Interfaces:**
- Produces:
  - `pub(crate) fn has_sidebar_sessions(ws: &Workspace) -> bool`;
  - `pub(crate) fn keyed_sidebar_sessions(ws: &Workspace) -> impl Iterator<Item = (u32, &AgentSession)>`;
  - `pub(crate) fn sidebar_session(ws: &Workspace, key: u32) -> Option<&AgentSession>`.

  These follow `sidebar_sessions`' rule.
- Clicking the row needs no change: `focus_agent_surface(surface_id)` shows the tab, and Task 4's
  release resumes it.

- [ ] **Step 1: Write the failing tests**, gpui tests in `agents_section.rs` following its
  existing row tests:
  - `agent_candidates_list_a_waiting_conversation`;
  - `a_waiting_conversation_row_carries_its_remembered_badge`;
  - `a_resumed_conversation_has_one_row`, with live and remembered on one surface.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(sidebar): list waiting conversations in the Agents section`

### Task 7: FORK.md, a dev build, Jan's check, install

**Files:**
- Modify: `FORK.md`. Check that the hook table has a row for every hook from Tasks 1–6. Add this
  feature's manual check under "Dev build". Update "Installed on:" at the end.

- [ ] **Step 1: Bundle the dev build** with FORK.md's "Dev build" commands: `runtime_shaders`,
  `bundle-macos.sh --version 0.20.0 --arch aarch64`, ad-hoc `codesign`, then
  `codesign --verify --deep --strict`. Expected: the bundle is built and signed.
- [ ] **Step 2: Jan's manual check**, outside the sandbox. Run
  `open -n --env PANEFLOW_HOME=$HOME/.paneflow-fork-dev dist/PaneFlow.app`, then ask Jan to
  confirm:
  1. `+` on a project starts Claude Code directly, and ⌘⌥T still opens the picker.
  2. Three Claude tabs end up 🟢 Done, 🟡 Needs you and 🔵 Working, shown as filled badges on the
     tab, folded project and Agents rows.
  3. **"Stop everything and quit", then reopen.**
     - The tab on screen resumes at once.
     - The others show outlined Done, Needs you and blue "⚠ Stopped" badges, with no
       notification.
     - Opening one resumes it, and its live badge takes over. Also open one within the first two
       seconds.
  4. **"Keep sessions running" while one tab still waits, then reopen.** It still waits with its
     badge, and opening it resumes it.
  5. **Close a waiting tab and restart.** It doesn't come back.
  6. **Light theme, and a narrow sidebar with long titles.** The badges are readable and whole.
  7. Afterwards, `grep -c paneflow-fork-dev ~/.claude/settings.json ~/.claude.json` prints 0.

  Any mismatch goes back to the owning task.
- [ ] **Step 3: Commit and push.** `docs(fork): document resume-on-open and badges`, then fetch and
  push over SSH.
- [ ] **Step 4: Install, after asking Jan first.**
  1. Jan quits PaneFlow with "Stop everything and quit".
  2. Move `/Applications/PaneFlow.app` to `~/Applications/PaneFlow-fork-previous.app`, replacing
     any older copy there.
  3. Copy the new bundle with `ditto` to `/Applications/PaneFlow.app` and verify `codesign`.
  4. Jan reopens it. This first restart shows ⚪ Idle for every waiting tab, because the previous
     worker saved no dots.
  5. Fill FORK.md's "Installed on:" line and push.

### Task 8: Keep a tab's earlier status after its resume (design addendum)

Added after Jan's first manual check. A tab that showed "Needs you" before a "Stop everything"
restart showed ⚪ Idle after it. The tab was on screen, so it resumed at once. Claude's resume made
`status.sh` write `new`, and nothing remembered the earlier status. The design doc's "Addendum: the
status after a resume" is the spec. The worker and `crates/paneflow-fork` stay unchanged.

**Files:**
- Modify:
  - `src-app/src/app/fork_resume.rs`: the carried store, `fork_mark_resumed`, the standing and
    shadow rules, and tests.
  - `src-app/src/app/sidebar/fork_dot.rs`: `Badge.resumed` and the five tooltips after a resume.
  - `src-app/src/app/ai_types.rs`: `AgentSession.fork_resumed: bool`, default `false`.
  - `src-app/src/app/conversation_restore.rs`: one call in the drain's Write arm.
  - `FORK.md`: the hook rows, the intro's home files, rebase invariant 8, and manual check 3.

**Interfaces:**
- Consumes: `ForkResume` (`remembered`, `last_dot`, `snapshot`/`persist_waiting`'s ordered atomic
  write), `remembered_session`, `remember_parked`, `forget_ended`, `remembered_stands`,
  `shadowed_by_live`, `keyed_sidebar_sessions`, `sidebar_session`, `same_conversation`, and
  `Badge::of_session`.
- Produces:
  - `ForkResume.carried: HashMap<String, Dot>`, keyed by conversation id. It is read in
    `load(Some(home))` from `carried_path_in(home) = home/fork/carried.json`, with the JSON
    `{"version":1,"carried":{"<id>":"<wire dot>"}}` in `Dot`'s wire names. The cap is 1000
    entries.
  - `ForkResume::saved_dot(&self, id: &str) -> Option<Dot>`. When `last_dot(id)` is `Some(New)` or
    `None`, it returns `carried.get(id)` if present, else `last_dot(id)`. Any other `last_dot`
    wins.
  - `ForkResume.resumed: HashMap<u64, bool>` maps a surface to whether a live session has been seen
    since the resume.
  - `AgentSession.fork_resumed: bool`.
  - `Badge.resumed: bool`, set from `session.fork_resumed` in `of_session`.
  - `impl App { pub(crate) fn fork_mark_resumed(&mut self, terminal: &Entity<TerminalView>, cx: &mut Context<Self>) }`

- [ ] **Step 1: Write the failing tests.**
  - In `fork_dot.rs`:
    - `a_resumed_badge_says_what_was_lost`: for `Badge { dot, remembered: true, resumed: true }`,
      `tooltip()` returns exactly:
      - Waiting: "Needed you before the restart; the question was lost, so ask again"
      - Error: "Error before the restart; resumed and waiting for your next message"
      - Done: "Done before the restart; resumed and waiting for your next message"
      - Working: "Was working when PaneFlow stopped; resumed, tell Claude to continue"
      - Background: "Was running a background task when PaneFlow stopped; resumed, tell Claude to continue"

      `New` returns `Dot::New.tooltip()`.
    - `a_resumed_badge_keeps_its_word_and_outline`: a resumed badge's `word()` and `glyph()` equal
      the plain remembered badge's (Working says "Stopped").
  - In `fork_resume.rs`, plain `#[test]`s:
    - `carried_statuses_round_trip_through_their_file`.
    - `a_missing_or_corrupt_carried_file_reads_as_empty`.
    - `a_carried_status_stands_in_for_a_saved_idle`:
      - last `New`, carried `Waiting` → `Waiting`;
      - last `None`, carried `Error` → `Error`;
      - last `Done`, carried `Waiting` → `Done`;
      - last `New`, nothing carried → `New`.
  - In `fork_resume.rs`, gpui tests. Use homeless globals (`load(None)`, or `waiting_on`, with
    `last_dots`/`carried` inserted directly), per the I1 rule.
    - `the_tab_shown_at_startup_keeps_its_saved_status_after_its_resume`: a saved `Waiting` and a
      shown tab. After the drain types the resume, `fork_waiting` holds an entry for the surface
      with `fork_dot == Some(Waiting)`, `fork_remembered` and `fork_resumed`, and `carried` holds
      the id.
    - `a_held_tab_keeps_its_badge_after_its_resume`: a parked `Done` is released by showing it. The
      entry stays, now `fork_resumed`.
    - `a_resumed_badge_stays_while_the_live_session_is_idle`: a live `AgentSession` on the surface
      with `fork_dot` `None`, then `Some(New)`. After `fork_release_shown`, the entry stands, and
      `sidebar_sessions` yields exactly one session for the surface: the remembered `Waiting`.
    - `a_resumed_badge_ends_when_claude_acts`: the live `fork_dot` becomes `Working`. The entry is
      gone, `carried` no longer holds the id, and `sidebar_sessions` yields the live `Working`.
    - `a_resumed_badge_ends_when_claude_exits_without_acting`: the live session is seen at `New`,
      then leaves `agent_sessions`. The entry is gone and nothing is carried.
    - `a_saved_idle_shows_the_live_badge_after_the_resume`: the saved dot is `New`. After the
      resume there is no entry and nothing carried.
    - `a_resumed_badge_survives_another_cwd`: the live signal records the same id with a different
      cwd. The entry stands, because the check is `same_conversation`, not `==`.
    - `an_offered_resume_carries_nothing`: the M1 path (`OfferResume`) leaves no entry and nothing
      carried.
    - `a_live_owner_elsewhere_carries_nothing`: the drain's live-owner arm types nothing, so there
      is no entry.
- [ ] **Step 2: Run them.** They fail: the names don't exist yet.
- [ ] **Step 3: Implement.**
  - **Where the resume is marked.** Call `self.fork_mark_resumed(&terminal, cx)` right after
    `write_conversation_resume` in the drain Write arm's no-owner branch, and nowhere else.
  - **What `fork_mark_resumed` does.** It reads the terminal's recorded ref and
    `saved_dot(&ref.id)`.
    - For a Claude conversation whose dot is Waiting, Error, Done, Working or Background: insert or
      update the surface's `fork_waiting` entry with `fork_resumed = true`, set
      `remembered[surface]`, set `resumed[surface] = false`, set `carried[id]`, and persist.
    - Otherwise: remove any entry for the surface, remove `carried[id]` and persist if it changed.
    - `cx.notify()` when anything changed.
  - **When a resumed entry stands.** In `remembered_stands`, check the banner as today
    (`ResumeFailed`, `FolderMissing` and `OfferResume` end it). Compare `remembered[surface]`
    with `same_conversation` instead of `==`.
    - With a live session on the surface: the entry stands while that session's `fork_dot` is
      `None` or `Some(New)`, and marks it seen.
    - With no live session: the entry stands only while not seen.
  - **Held entries.** They keep today's rule: a live session ends them.
  - **When an entry ends.** It also removes `resumed[surface]` and `carried[id]`, and persists.
    Restructure `forget_ended`/`fork_forget_ended` as needed.
  - **Shadowing.** `shadowed_by_live` doesn't hide a resumed entry whose live session is `None` or
    `New`. `keyed_sidebar_sessions` and `sidebar_session` hide that live session instead. Every
    sidebar reader then sees one session per surface.
  - **Saved statuses.** `remember_parked` and `fork_mark_resumed` read `saved_dot`, not `last_dot`.
  - **Writing `carried.json`.** Persist through the same ordered off-thread writer as
    `waiting.json` (generation guard, `paneflow_home::write_atomically`, `smol::unblock`). Never
    write on the render thread.
  - **The upstream exit path.** Check how upstream removes or keeps an `AgentSession` when Claude
    exits to the shell. If it keeps a finished session, "exits" means that state, and the exit test
    uses the real path.
- [ ] **Step 4: Run** the new tests, then `fork_resume`, `fork_dot`, `agents` and `conversation`,
  then the full gate. Expected: all pass. The known `paneflow-ai-hook` flake is rerun alone.
- [ ] **Step 5: Update FORK.md.**
  - Add the `conversation_restore.rs` row for `fork_mark_resumed`.
  - Extend the `ai_types.rs` row with `fork_resumed`.
  - Add `<home>/fork/carried.json`, written by the app, to the intro.
  - Add rebase invariant 8: "`fork_mark_resumed` runs only where a resume is typed."
  - Manual check 3 becomes: "The tab on screen resumes at once and keeps its outlined badge until
    you send Claude a message. The others show outlined Done, Needs you and blue '⚠ Stopped'…"
- [ ] **Step 6: Commit.** `feat(fork): keep a tab's earlier status after its resume`, with no
  attribution. Don't push.

**Review focus for this task:**
- A Keep restart, whose kept session is never typed into: nothing is carried.
- A resume typed into a pane that has no saved status: the live badge shows at once.
- A badge that never ends: Claude acts, exits, or the tab closes.
- Exactly one sidebar session per surface.
- Upstream behaviour without the global.
