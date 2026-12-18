# PaneFlow fork: setup and status dots Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A fork of PaneFlow v0.20.0 whose sidebar shows Jan's six Claude status dots, read from his
`zed-thread-status` hook's state files, built and running on his Mac.

**Architecture:** A new crate `paneflow-fork` holds all fork logic: the `Dot` type, reading the state
files, a synthesised OSC 7501 declaration, and a debounced folder watcher. The worker
(`paneflow-serve`) treats that declaration as the agent's own, so status, notifications, unread,
`ps` and `wait` follow the dot. The worker also publishes `fork_dot`. The window
(`src-app`) carries `fork_dot` into its agent sessions and draws dots wherever the sidebar draws an
agent status. Upstream files change only at small hook points listed in `FORK.md`.

**Tech Stack:** Rust (toolchain pinned by `rust-toolchain.toml`: 1.98.0 at v0.20.0), GPUI, `notify` 7,
`serde`, `cargo-nextest`.

**Spec:** `docs/fork/2026-12-18-paneflow-fork-dots-design.md` in the fork (until Task 1 moves it:
`/Users/jan.bednar/test/docs/superpowers/specs/2026-12-18-paneflow-fork-dots-design.md`).

## Global Constraints

- Repo: public GitHub fork of `arthjean/paneflow` under `Creeperface01`, cloned at
  `~/github/paneflow`; remote `upstream` = `https://github.com/arthjean/paneflow.git`.
- Base: upstream tag `v0.20.0`. Work branch `fork` (made the fork's default branch); upstream's
  `main` is never rewritten.
- Fork code lives only in `crates/paneflow-fork/` and `src-app/src/app/sidebar/fork_dot.rs`. Every
  other change is a hook point, and each one is listed in `FORK.md` (file, function, why).
- No comments in Rust code or configuration, matching upstream's rule.
- Commit messages in upstream's style, for example `feat(sidebar): draw status dots`. Never Jan's
  Jira format. No `Co-Authored-By`, no Claude or AI attribution anywhere in commits.
- Gate for every task: `cargo fmt --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo nextest run --workspace --locked --profile ci`.
- State folder: `${ZTS_STATE_DIR:-${TMPDIR:-/tmp}/zed-thread-status}`. Files `<key>.main` (first
  line `new|working|waiting|done|background|error`) and `<key>.sub.<agent>` markers. `<key>` = the
  Claude session id with every character outside `[A-Za-z0-9_-]` replaced by `_`. Any marker → 🟡.
- Dot → declared state: new→`idle`, working→`working`, waiting→`blocked`, done→`done`,
  background→`working`, error→`error`.
- Urgency, most urgent first: 🟡 waiting > 🔴 error > 🔵 working > 🟣 background > 🟢 done > ⚪ new.
- The dot applies only to sessions whose runtime slug is `claude-code`, while their lifecycle is
  running, and once their `provider_session_id` is known.
- A dot change reaches the sidebar within about 1 s.
- macOS Apple Silicon only. Sandboxed commands can't write `~/github` or run `gh`. Run those
  outside the sandbox, or from a session started in `~/github/paneflow`.

## Review Focus

1. **Write storms from other sessions.** Zed sessions write the same folder too. A burst of 20
   writes must not trigger 20 sweeps (debounce test, Task 3).
2. **Folder missing after a reboot.** macOS clears `TMPDIR`. The watcher must create the folder and
   still fire on the first write (Task 3).
3. **A session before its first hook.** There is no `provider_session_id` yet, so there is no dot
   and PaneFlow's own behaviour applies. The dot appears after the first hook (Task 4).
4. **A worker restart while a session is 🟡.** It must not send the "needs input" notification a
   second time (Task 4).
5. **`/clear` or a resume that changes the session id.** The dot follows the new id from the latest
   hook (Task 4).

---

### Task 1: Fork, clone, baseline build, fork documents

**Files:**
- Create: `FORK.md`, `docs/fork/2026-12-18-paneflow-fork-dots-design.md`,
  `docs/fork/2026-12-18-paneflow-fork-dots-plan.md` (copies of the spec and this plan)

**Interfaces:**
- Produces: a branch `fork` at `v0.20.0` that builds and passes the gate; `FORK.md` with an empty
  "Hook points" table (columns File | Function | Why) and a "Rebase onto a new release" section.

- [ ] **Step 1: Fork and clone (outside the sandbox)**

```bash
gh repo fork arthjean/paneflow --clone=false
git clone https://github.com/Creeperface01/paneflow.git ~/github/paneflow
cd ~/github/paneflow
git remote add upstream https://github.com/arthjean/paneflow.git
git fetch upstream --tags
git switch -c fork v0.20.0
```

Expected: `git describe --tags` prints `v0.20.0`.

- [ ] **Step 2: Fetch the terminal engine and build**

Run: `scripts/fetch-libghostty.sh && cargo build --release -p paneflow-app`
Expected: the build finishes. rustup installs 1.98.0 by itself on first use.

- [ ] **Step 3: Run the baseline gate**

Run: `cargo install cargo-nextest --locked` (if missing), then the three gate commands.
Expected: all pass. If an upstream test fails at `v0.20.0`, record its name in `FORK.md` under
"Known upstream failures" and stop to tell Jan before going on.

- [ ] **Step 4: Write `FORK.md` and copy the spec and plan into `docs/fork/`**

`FORK.md` sections:
1. What the fork changes, in one paragraph.
2. Hook points table, empty for now.
3. Rebase onto a new release:
   1. `git fetch upstream --tags`
   2. `git rebase --onto <new-tag> v0.20.0 fork`, with the old base tag recorded in `FORK.md`
   3. fix any broken hook point
   4. run the gate
   5. update the base tag recorded in `FORK.md`
4. Known upstream failures.
5. Troubleshooting: dots missing ⇒ check `TMPDIR` / `ZTS_STATE_DIR` in PaneFlow's environment.

- [ ] **Step 5: Commit, push, make `fork` the default branch**

```bash
git add FORK.md docs/fork
git commit -m "docs(fork): add the fork's design, plan and FORK.md"
git push -u origin fork
gh repo edit Creeperface01/paneflow --default-branch fork
```

---

### Task 2: `paneflow-fork` crate — `Dot` and the state files

**Files:**
- Create: `crates/paneflow-fork/Cargo.toml`, `crates/paneflow-fork/src/lib.rs`,
  `crates/paneflow-fork/src/dot.rs`, `crates/paneflow-fork/src/state_files.rs`
- Modify: `Cargo.toml` (workspace `members`; hook point)

**Interfaces:**
- Produces:
  - `pub enum Dot { New, Done, Background, Working, Error, Waiting }`. It derives `Clone, Copy,
    Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize` with
    `#[serde(rename_all = "snake_case")]`. The declaration order is the urgency order, so `Ord` is
    urgency.
  - `Dot::ALL: [Dot; 6]`, `Dot::parse(word: &str) -> Option<Dot>`,
    `Dot::wire(self) -> &'static str`, `Dot::declared_state(self) -> &'static str`,
    `Dot::tooltip(self) -> &'static str`
  - `pub const CLAUDE_RUNTIME_SLUG: &str = "claude-code";`
  - `pub fn state_dir() -> PathBuf`
  - `pub fn state_dir_from(zts_state_dir: Option<OsString>, tmpdir: Option<OsString>) -> PathBuf`
  - `pub fn file_key(session_id: &str) -> String`
  - `pub fn read_dot(dir: &Path, session_id: &str) -> Option<Dot>`

- [ ] **Step 1: Write the failing tests** in `dot.rs` and `state_files.rs` test modules

```rust
#[test]
fn parse_reads_every_hook_word_and_nothing_else() {
    for (word, dot) in [("new", Dot::New), ("working", Dot::Working), ("waiting", Dot::Waiting),
        ("done", Dot::Done), ("background", Dot::Background), ("error", Dot::Error)] {
        assert_eq!(Dot::parse(word), Some(dot));
        assert_eq!(dot.wire(), word);
    }
    assert_eq!(Dot::parse("  done\n"), Some(Dot::Done));
    assert_eq!(Dot::parse("busy"), None);
    assert_eq!(Dot::parse(""), None);
}

#[test]
fn urgency_runs_waiting_error_working_background_done_new() {
    let mut dots = [Dot::Working, Dot::New, Dot::Waiting, Dot::Done, Dot::Error, Dot::Background];
    dots.sort();
    assert_eq!(dots, [Dot::New, Dot::Done, Dot::Background, Dot::Working, Dot::Error, Dot::Waiting]);
}

#[test]
fn each_dot_declares_a_state_paneflow_understands() {
    assert_eq!(Dot::ALL.map(Dot::declared_state),
        ["idle", "done", "working", "working", "error", "blocked"]);
    assert_eq!(Dot::ALL.map(Dot::tooltip),
        ["New / idle", "Done", "Background task running", "Working", "Error", "Needs you"]);
}

#[test]
fn file_key_keeps_uuids_and_replaces_everything_outside_the_hook_set() {
    assert_eq!(file_key("13908b1a-74d4-4360-a682-0c3a0b5ee0d0"), "13908b1a-74d4-4360-a682-0c3a0b5ee0d0");
    assert_eq!(file_key("a/b c.d"), "a_b_c_d");
}

#[test]
fn state_dir_prefers_zts_state_dir_then_tmpdir_then_tmp() {
    assert_eq!(state_dir_from(Some("/x".into()), Some("/t/".into())), PathBuf::from("/x"));
    assert_eq!(state_dir_from(Some("".into()), Some("/t/".into())), PathBuf::from("/t/zed-thread-status"));
    assert_eq!(state_dir_from(None, None), PathBuf::from("/tmp/zed-thread-status"));
}
```

`read_dot` tests use a `tempfile::tempdir()` and session id `S1`:
- `read_dot_returns_the_main_state`: `S1.main` = `"working\n"` → `Some(Working)`.
- `read_dot_takes_only_the_first_line`: `"done\nextra"` → `Some(Done)`.
- `any_subagent_marker_makes_it_waiting`: `S1.main` = `done` plus empty `S1.sub.agent7` →
  `Some(Waiting)`.
- `a_marker_without_a_main_file_is_waiting`: only `S1.sub.x` → `Some(Waiting)`.
- `missing_or_garbage_files_give_none`: no files → `None`; `S1.main` = `busy` → `None`; non-UTF-8
  bytes → `None`.
- `another_sessions_marker_does_not_count`: `S10.sub.x` exists, `S1.main` = `done` → `Some(Done)`.
- `read_dot_uses_the_file_key`: session id `a/b` reads `a_b.main`.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo nextest run -p paneflow-fork`
Expected: FAIL to compile (`Dot` not defined).

- [ ] **Step 3: Implement the crate**

`state_dir_from` treats an empty value as unset, like the shell's `${VAR:-…}`. `read_dot` lists the
folder once and matches markers by the exact prefix `<key>.sub.`.

- [ ] **Step 4: Run the tests and the gate**

Run: `cargo nextest run -p paneflow-fork` and then the gate.
Expected: PASS.

- [ ] **Step 5: Add the hook point to `FORK.md` and commit**

```bash
git add Cargo.toml Cargo.lock crates/paneflow-fork FORK.md
git commit -m "feat(fork): read the zed-thread-status dots"
```

---

### Task 3: `DotOverride` and the folder watcher

**Files:**
- Create: `crates/paneflow-fork/src/declaration.rs`, `crates/paneflow-fork/src/watch.rs`
- Modify: `crates/paneflow-fork/Cargo.toml` (add `paneflow-host`, `notify` with the version
  `src-app/Cargo.toml` uses)

**Interfaces:**
- Consumes: `Dot` (Task 2).
- Produces:
  - `#[derive(Debug, Clone, Default, PartialEq, Eq)] pub struct DotOverride`, with
    `set(&mut self, dot: Option<Dot>) -> bool` (true when changed),
    `dot(&self) -> Option<Dot>` and
    `declaration(&self) -> Option<&paneflow_host::program_status::DeclaredStatus>`
  - `pub fn watch_state_dir(dir: &Path, on_change: impl Fn() + Send + 'static) -> std::io::Result<()>`.
    It keeps the watcher alive in a process-global, creates `dir` if it is missing, and calls
    `on_change` at most once per 100 ms burst.
  - `pub const UPDATES_DISABLED: bool = true;`

- [ ] **Step 1: Write the failing tests**

- `an_override_declares_the_dots_state`: `set(Some(Done))` returns true, `declaration().unwrap()`
  has `.state == "done"` and every other field at its default. `set(Some(Done))` again returns
  false. `set(None)` returns true and `declaration()` is `None`.
- `waiting_declares_blocked_and_background_declares_working`: `.state` values `"blocked"` and
  `"working"`.
- `the_watcher_creates_a_missing_folder_and_fires_on_a_renamed_write`: `dir =
  tempdir.join("zed-thread-status")`, which doesn't exist. Watch it with a callback that sends on
  an `mpsc` channel. Write `S1.main.tmp`, then rename it to `S1.main`. `recv_timeout(2 s)` is `Ok`,
  and `dir` exists.
- `a_burst_of_writes_fires_a_few_times_not_twenty`: 20 renames in a tight loop, then wait 500 ms.
  The callback count is between 1 and 3.

- [ ] **Step 2: Run to see them fail** — `cargo nextest run -p paneflow-fork`, expected compile
  failure.

- [ ] **Step 3: Implement** — `notify::recommended_watcher`, non-recursive. The debounce is a thread
  that waits for the first event, sleeps 100 ms, drains pending events and calls `on_change` once.

- [ ] **Step 4: Run tests and gate** — PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/paneflow-fork Cargo.lock
git commit -m "feat(fork): declare a dot and watch the state folder"
```

---

### Task 4: The worker follows the dot

**Files:**
- Modify (hook points): `crates/paneflow-serve/Cargo.toml`, `crates/paneflow-serve/src/state.rs`
  (`SessionEntry`, its constructors, `agent_declaration`, `to_value`, `WorkerState`, `derive`,
  `rebuild_from_home`), `crates/paneflow-serve/src/server.rs` (`publish`),
  `crates/paneflow-serve/src/worker.rs` (start-up)
- Test: the `tests` modules of `state.rs` and `worker.rs`

**Interfaces:**
- Consumes: `read_dot`, `state_dir`, `watch_state_dir`, `DotOverride`, `CLAUDE_RUNTIME_SLUG`.
- Produces:
  - `SessionEntry.fork: paneflow_fork::DotOverride`
  - `WorkerState::set_fork_dir(&mut self, dir: PathBuf)`
  - the wire field `"fork_dot"`: `Dot::wire()` or `null`, in `to_value()` and in `publish`'s frame
- Hook-point behaviour:
  - `agent_declaration()` returns `self.fork.declaration()` before `self.declared_status`, still
    only when `self.runtime()` is `Some`.
  - At the start of `derive()`, the entry's dot is refreshed when a fork dir is set: `read_dot`
    when the runtime slug is `claude-code`, the lifecycle is running and a Claude session id is
    known; otherwise `None`. The session id is `activity.provider_session_id`, falling back to the
    manifest's `last_hook.provider_session_id` (`paneflow_host::manifest::HookRecord`), which
    survives a worker restart.
  - `rebuild_from_home` refreshes dots before adopting the declared verdict, so a restart replays
    nothing.
  - `worker.rs` start-up calls `set_fork_dir(paneflow_fork::state_dir())`, then starts
    `watch_state_dir` with a callback that runs the existing `sweep(&worker)`.

- [ ] **Step 1: Write the failing tests** in `state.rs`. They use the existing helpers
  (`agent_row`, `frame`, `exited`, `running_state`, `notifications`), a temp state folder passed
  to `set_fork_dir`, and a SessionStart hook frame whose payload has `"session_id": "S1"`:
  - `a_dot_file_drives_a_running_claude_session`:
    - `S1.main` = working → after `sweep()`, `status() == "busy"` and
      `to_value()["fork_dot"] == "working"`
    - waiting → `"attention"` and `notifications == [KIND_NEEDS_INPUT]`
    - done → `"idle"`, `unread == true` and `notifications == [KIND_FINISHED]`
  - `background_is_busy_and_new_is_idle`: `"busy"` / `"idle"`, no notifications.
  - `an_error_dot_errors_and_notifies_once`: `"errored"`, `[KIND_NEEDS_INPUT]`, then a second
    sweep notifies nothing.
  - `an_exited_session_ignores_its_dot_file`: with `exited(agent_row)` and `S1.main` = waiting,
    `fork_dot` is null, nothing is notified, and the status matches what upstream gives without the
    file.
  - `no_dot_file_keeps_paneflows_behaviour`: `fork_dot` is null and
    `activity_source == ActivitySource::None`.
  - `a_session_before_its_first_hook_has_no_dot`: there is no hook frame and `S1.main` exists →
    `fork_dot` is null. After the hook frame and a sweep → `"working"`.
  - `a_new_session_id_moves_the_dot`: a hook with `session_id` S2 and `S2.main` = done, while
    `S1.main` = waiting → `fork_dot == "done"`.
  - `another_agents_session_ignores_a_dot_file`: a Codex row with a matching id → `fork_dot` is
    null.
  - `a_rebuilt_worker_does_not_renotify_a_waiting_dot`: write a manifest whose `last_hook` has
    `provider_session_id` `S1`, using the existing `manifest`/`hook` helpers, and set `S1.main` =
    waiting. Then a new `WorkerState` with `set_fork_dir` and `rebuild_from_home`, and `sweep()`
    notifies nothing while the status is `"attention"`.

  In `server.rs` tests: `a_published_frame_carries_fork_dot`.

  In `worker.rs` tests, modelled on
  `one_sweep_counts_one_sweep_and_one_snapshot_broadcast_in_worker_status`:
  `a_dot_file_write_is_broadcast_within_a_second`. Set `ZTS_STATE_DIR` to a temp folder before
  `open_with_config`. After writing `S1.main`, `projection_broadcasts` or `snapshot_broadcasts`
  rises within 1 s.

- [ ] **Step 2: Run to see them fail** — `cargo nextest run -p paneflow-serve`, expected FAIL.

- [ ] **Step 3: Implement the hook points**. Each one is a single call or field into `paneflow_fork`
  where possible.

- [ ] **Step 4: Run** `cargo nextest run -p paneflow-serve`, then the gate — PASS. Upstream's
  existing tests must pass unchanged.

- [ ] **Step 5: Add each hook point to `FORK.md`, commit**

```bash
git add crates/paneflow-serve Cargo.lock FORK.md
git commit -m "feat(serve): follow the zed-thread-status dot"
```

---

### Task 5: The window carries the dot and ranks dotted sessions

**Files:**
- Modify (hook points): `src-app/Cargo.toml`,
  - `src-app/src/app/host_agents.rs`: the `HostAgentRow` field, `row_from_snapshot`,
    `row_from_event`, and the copy into the session next to
    `session.program_status_capable = …`
  - `src-app/src/ai_types.rs`: an `AgentSession` field, plus its constructors
  - `src-app/src/app/sidebar/agents.rs`: `AgentRank::of`

**Interfaces:**
- Consumes: `paneflow_fork::Dot`; the wire field `fork_dot` (Task 4).
- Produces: `HostAgentRow.fork_dot: Option<Dot>`, `AgentSession.fork_dot: Option<Dot>`.
  `AgentRank::of` returns `Idle` (not `NoStatus`) for a `Finished`, read session whose `fork_dot`
  is `Some`.

- [ ] **Step 1: Write the failing tests**
  - `row_from_snapshot_reads_fork_dot`: `"fork_dot": "background"` → `Some(Background)`; missing
    or `"busy"` → `None`.
  - `row_from_event_reads_fork_dot`: the same through an event frame.
  - `a_read_session_with_a_dot_ranks_idle`: `Finished`, `program_status_capable: false`,
    `fork_dot: Some(Done)` → `AgentRank::of(&s, false) == Idle` and
    `AgentRank::of(&s, true) == Done`. Without the dot → `NoStatus`, as upstream.

- [ ] **Step 2: Run to see them fail** — `cargo nextest run -p paneflow-app`, expected FAIL.

- [ ] **Step 3: Implement the hook points.**

- [ ] **Step 4: Run tests and gate** — PASS.

- [ ] **Step 5: `FORK.md`, commit**

```bash
git add src-app FORK.md Cargo.lock
git commit -m "feat(app): carry the fork dot into agent sessions"
```

---

### Task 6: The sidebar draws the dots

**Files:**
- Create: `src-app/src/app/sidebar/fork_dot.rs`
- Modify (hook points):
  - `src-app/src/app/sidebar/mod.rs`: the module declaration
  - `meta.rs`: `SidebarAgentSummary` and `sidebar_agent_summary`
  - `lane.rs`: `infer_lane` and the agent branch of `render_lane`
  - `agents_section.rs`: `AgentRow`, `agent_rows`, `render_agent_status`
  - `status_groups.rs`: `tab_group_status`

**Interfaces:**
- Consumes: `AgentSession.fork_dot`, `AgentRank` (Task 5).
- Produces:
  - `pub(super) enum Pick { Dot { dot: Dot, rank: AgentRank }, Other(AgentRank) }`
  - `pub(super) fn pick(sessions: &[(Option<Dot>, AgentRank)]) -> Option<Pick>`. Other agents rank
    as Blocked=Waiting, Errored=Error, Working=Working, Done=Done. A tie goes to the dot. The result
    is `None` when the winner is another agent at Idle or NoStatus.
  - `pub(super) struct ForkMark { pub dot: Dot, pub idle: bool }`, where `idle` means that
    session's rank is Idle
  - `SidebarAgentSummary.fork: Option<ForkMark>`
  - `AgentRow.fork: Option<Dot>`
  - `pub(super) fn render_dot(dot: Dot, count: usize, row_key: &str, ui: crate::theme::UiColors) -> AnyElement`:
    a filled circle with `debug_selector` `fork-dot-<wire>`, the tooltip `Dot::tooltip`, and the
    count when it is above 1
- Hook-point behaviour:
  - `sidebar_agent_summary` sets `fork` from `pick`. It returns a summary for idle dots too, with
    state `Finished` used only as a placeholder.
  - `render_lane` draws `render_dot` whenever `summary.fork` is `Some`.
  - `infer_lane` lets an open PR win over an idle `ForkMark`.
  - `tab_group_status` returns `AgentGroupStatus::Idle` for an idle `ForkMark`.
  - `render_agent_status` draws the row's dot whenever `row.fork` is `Some`, Idle rank included.

- [ ] **Step 1: Write the failing tests** (`fork_dot.rs` tests module, plus one in each touched
  file):
  - `pick_follows_the_dot_order_not_paneflows`: an unread Claude Done and a Claude Working →
    `Dot { dot: Working, .. }`.
  - `pick_purple_beats_green_and_loses_to_blue`.
  - `pick_lets_another_agents_need_you_win_over_a_working_dot`: Codex Blocked and Claude Working →
    `Other(Blocked)`.
  - `pick_prefers_the_dot_on_a_tie`: Codex Blocked and Claude Waiting → `Dot { dot: Waiting, .. }`.
  - `pick_ignores_idle_other_agents`: `[(None, Idle)]` → `None`; `[]` → `None`.
  - `a_summary_of_only_seen_green_is_an_idle_mark`: `sidebar_agent_summary` → `Some`, with
    `fork == Some(ForkMark { dot: Done, idle: true })`.
  - `an_idle_mark_goes_to_the_idle_group`: `tab_group_status` → `Idle`.
  - `an_open_pr_wins_over_an_idle_mark_but_not_over_a_working_one`: `infer_lane`.
  - `the_agents_section_draws_a_dot_for_a_claude_row`: follow the existing `gpui::test` pattern in
    `sidebar/agents.rs`, and assert that `fork-dot-background` is present and `agent-no-status` is
    absent.

- [ ] **Step 2: Run to see them fail** — `cargo nextest run -p paneflow-app sidebar`, expected FAIL.

- [ ] **Step 3: Implement `fork_dot.rs` and the hook points.**

- [ ] **Step 4: Run tests and gate** — PASS.

- [ ] **Step 5: `FORK.md`, commit**

```bash
git add src-app FORK.md
git commit -m "feat(sidebar): draw zed-thread-status dots"
```

---

### Task 7: No updates, a dev build, Jan's check, switch-over

**Files:**
- Modify (hook point): `src-app/src/update/checker.rs` (`check_github_release`)
- Modify: `FORK.md` (hook point, the dev-build and switch-over commands)

**Interfaces:**
- Consumes: `paneflow_fork::UPDATES_DISABLED`.

- [ ] **Step 1: Write the failing test** `a_fork_build_never_reports_an_update` in `checker.rs`. It
  builds the telemetry client the way the existing `checker.rs` tests do and asserts that
  `check_github_release` returns `UpdateStatus::UpToDate`.

- [ ] **Step 2: Run to see it fail**, then implement the early return when `UPDATES_DISABLED`, then
  run it and the gate — PASS.

- [ ] **Step 3: Bundle a dev build**

Run: `scripts/bundle-macos.sh --version 0.20.0-fork.1 --arch aarch64`, then ad-hoc sign the
produced `.app` (`codesign --force --deep -s - <app>`) if the script did not sign it.
Expected: a `.app` that opens. Write the exact commands into `FORK.md`.

- [ ] **Step 4: Jan's manual check with a separate home**

Run (outside the sandbox): `open -n --env PANEFLOW_HOME=$HOME/.paneflow-fork-dev <app>`. Start
`claude` in two panes of one project and ask Jan to confirm:
- each of 🔵 🟡 🟢 🟣 🔴 ⚪ on the session row, the tab row and the project row
- 🟢 moves to Idle after he opens it
- `paneflow ps --json` shows `fork_dot`

Any mismatch goes back to the owning task.

- [ ] **Step 5: Commit and push**

```bash
git add src-app FORK.md
git commit -m "feat(fork): never install upstream updates"
git push
```

- [ ] **Step 6: Switch-over — ask Jan first, then do it together**
  1. In the official app, quit with "Stop everything and quit".
  2. Move `/Applications/PaneFlow.app` to `~/Applications/PaneFlow-official.app` to keep it for
     rollback.
  3. Copy the fork's `.app` to `/Applications/PaneFlow.app`.
  4. Write `{"agent_panel": {"notify_when_agent_waiting": "PrimaryScreen"}}` to
     `~/.paneflow/paneflow.json`, merging if the file exists by then.
  5. Open it and resume the sessions with `claude --resume`.
  6. Note the date and the installed version in `FORK.md`.
