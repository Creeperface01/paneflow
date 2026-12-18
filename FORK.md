# PaneFlow fork

## What the fork changes

This fork shows Jan's six Claude Code status dots in the PaneFlow sidebar: 🔵 working, 🟡 waiting, 🟢 done, 🟣 background, 🔴 error, ⚪ new. The dots are read from the state files written by the `zed-thread-status` hook, in `${ZTS_STATE_DIR:-${TMPDIR:-/tmp}/zed-thread-status}`. The fork code lives in `crates/paneflow-fork/` and `src-app/src/app/sidebar/fork_dot.rs`. Every other change to upstream code is a hook point listed below. The fork never installs upstream updates. The design and the implementation plan are in `docs/fork/`.

## Hook points

| File | Function | Why |
|------|----------|-----|
| `Cargo.toml` | `[workspace] members` and `[workspace.dependencies]` | Register the fork crate |
| `crates/paneflow-serve/Cargo.toml` | `[dependencies]` | The worker uses the fork crate |
| `crates/paneflow-serve/src/state.rs` | `SessionEntry`, field `fork` | Holds the session's dot and the Claude session id of its last hook |
| `crates/paneflow-serve/src/state.rs` | `SessionEntry::from_manifest` | Remembers the Claude session id of the manifest's `last_hook`, so the dot survives a worker restart; a `last_hook` that ended its session names none |
| `crates/paneflow-serve/src/state.rs` | `merge_core_row` | Carries the held `fork` within one generation only, so a restarted session starts without the old dot, and takes the Claude session id of the core row's `last_hook`; a `last_hook` that ended its session forgets the id, so a new Claude in the same shell waits for its own first hook |
| `crates/paneflow-serve/src/state.rs` | `SessionEntry::follow_fork_dot` (new) | Re-reads the dot while the session runs and its foreground runtime is Claude, for `derive` and `rebuild_from_home` |
| `crates/paneflow-serve/src/state.rs` | `SessionEntry::agent_declaration` | The dot's declaration wins over the agent's own, so `Status`, notifications, unread, `paneflow ps` and `paneflow wait` follow the dot |
| `crates/paneflow-serve/src/state.rs` | `SessionEntry::to_value` | Puts `fork_dot` on the worker's session snapshot, which the desktop reads |
| `crates/paneflow-serve/src/state.rs` | `WorkerState`, field `fork_dir`, `WorkerState::new`, `WorkerState::set_fork_dir` | The worker knows the state folder |
| `crates/paneflow-serve/src/state.rs` | `WorkerState::rebuild_from_home` | Reads each rebuilt session's dot and adopts its verdict before the first derive, so a restart records, notifies and counts nothing |
| `crates/paneflow-serve/src/state.rs` | `WorkerState::derive` | Re-reads the dot before each verdict, so a Claude that exited to its shell drops the dot |
| `crates/paneflow-serve/src/server.rs` | `Worker::publish` | Puts `fork_dot` on each event frame |
| `crates/paneflow-serve/src/worker.rs` | `open_with_build_id` | Sets the state folder before the rebuild, and sweeps when a state file changes |
| `crates/paneflow-serve/src/state.rs`, `crates/paneflow-serve/src/worker.rs` | `mod tests`: the tests after `a_program_that_declares_nothing_and_sends_no_hook_counts_nothing`, and `a_dot_file_write_is_broadcast` with its `projection_broadcasts` helper | The fork's worker tests |
| `crates/paneflow-serve/src/server.rs` | `mod tests` (new) | Tests that event frames carry `fork_dot` |
| `src-app/Cargo.toml` | `[dependencies]` | The desktop uses the fork crate |
| `src-app/src/app/host_agents.rs` | `HostAgentRow`, field `fork_dot` | Carries the worker's dot on the row |
| `src-app/src/app/host_agents.rs` | `row_from_snapshot`, `row_from_event` | Read `fork_dot` from snapshot entries and event frames; some dot changes arrive only in snapshots |
| `src-app/src/app/host_agents.rs` | `projected_session` | Copies the row's dot into the session |
| `src-app/src/app/host_agents.rs` | `mod tests`: `row_from_snapshot_reads_fork_dot`, `row_from_event_reads_fork_dot` | Fork tests |
| `src-app/src/ai_types.rs` | `AgentSession`, field `fork_dot`, `AgentSession::new` | The session holds the dot |
| `src-app/src/app/ipc_handler/surface_methods.rs` | `build_fleet_rows` | Puts the session's `fork_dot` (null without a dot) on each hooked row of `fleet.list`, which `paneflow ps --json` prints |
| `src-app/src/app/ipc_handler/surface_methods.rs` | `mod tests`: `build_fleet_rows_puts_the_fork_dot_on_hooked_rows` | Fork test |
| `src-app/src/app/sidebar/agents.rs` | `AgentRank::of` | A read, finished session with a dot ranks `Idle`, not `NoStatus` |
| `src-app/src/app/sidebar/agents.rs` | `mod tests`: `a_read_session_with_a_dot_ranks_idle` | Fork test |
| `src-app/src/app/sidebar/mod.rs` | module list, `mod fork_dot` | Declares the fork's sidebar module |
| `src-app/src/app/sidebar/meta.rs` | `SidebarAgentSummary`, field `fork` | Carries the winning dot (`ForkMark`) to the row's lane and status group |
| `src-app/src/app/sidebar/meta.rs` | `sidebar_agent_summary` | Collects each session's dot, rank and runtime and lets `fork_dot::summary` decide any row that holds a dot: everything ranks in one urgency order, the more urgent PaneFlow rank winning a tie of levels before the dot does. A winning dot is drawn even when idle (⚪, or 🟢 once seen), with state `Finished` as a placeholder that is never drawn; a winning other agent gets PaneFlow's badge for its own rank and count. A row without a dot keeps PaneFlow's own summary |
| `src-app/src/app/sidebar/lane.rs` | `infer_lane` | An open pull request wins over an idle dot; any other dot wins over it, as PaneFlow's status does |
| `src-app/src/app/sidebar/lane.rs` | `render_lane` | Draws the dot in place of PaneFlow's spinner or badge whenever the summary carries one, on tab rows and workspace rows |
| `src-app/src/app/sidebar/status_groups.rs` | `tab_group_status` | An idle dot puts the tab in the Idle group |
| `src-app/src/app/sidebar/agents_section.rs` | `AgentRow`, field `fork`, `agent_rows` | The Agents section row carries its session's dot |
| `src-app/src/app/sidebar/agents_section.rs` | `render_agent_status` | Draws the row's dot in place of the spinner, the badge or `No status`, idle rows included |
| `src-app/src/app/sidebar/space_switcher.rs` | `render_attention_mark` | `fork: None` on its summary; the hidden-space button keeps PaneFlow's glyphs |
| `src-app/src/app/sidebar/meta.rs`, `lane.rs`, `status_groups.rs`, `tab_row.rs`, `agents_section.rs` | `mod tests`: `fork: None` on the existing summary and row literals | The new field |
| `src-app/src/app/sidebar/meta.rs`, `lane.rs`, `status_groups.rs`, `agents_section.rs` | `mod tests`: `a_summary_of_only_seen_green_is_an_idle_mark`, `an_open_pr_wins_over_an_idle_mark_but_not_over_a_working_one`, `an_idle_mark_goes_to_the_idle_group`, `the_agents_section_draws_a_dot_for_a_claude_row` | Fork tests |
| `src-app/src/update/checker.rs` | `check_github_release`, `mod tests`: `a_fork_build_never_reports_an_update` | Returns `UpToDate` first when `paneflow_fork::UPDATES_DISABLED`, so the fork never fetches or installs an upstream release |

## Dev build

The fork build is identified by its base tag and commit, not by its version string: the binaries report the workspace version `0.20.0`, and `scripts/bundle-macos.sh` refuses a `--version` that differs from it.

This Mac has only the Command Line Tools, so the build-time Metal compiler is missing and the build uses runtime shaders:

```bash
cargo build --release --target aarch64-apple-darwin -p paneflow-app -p paneflow-host --features gpui_platform/runtime_shaders
scripts/bundle-macos.sh --version 0.20.0 --arch aarch64
codesign --force --deep -s - dist/PaneFlow.app
codesign --verify --deep --strict dist/PaneFlow.app
```

On a Mac with Xcode installed (`sudo xcode-select -s /Applications/Xcode.app`) drop the feature flag:

```bash
cargo build --release --target aarch64-apple-darwin -p paneflow-app -p paneflow-host
```

The bundle is `dist/PaneFlow.app`; `dist/` is ignored by git.

Manual check on a separate home, which leaves `~/.paneflow` and the installed app alone:

```bash
open -n --env PANEFLOW_HOME=$HOME/.paneflow-fork-dev dist/PaneFlow.app
```

## Switch-over

Ask Jan first, then do it together.

1. In the official app, quit with "Stop everything and quit".
2. `mv /Applications/PaneFlow.app ~/Applications/PaneFlow-official.app` keeps the official app for rollback.
3. `cp -R dist/PaneFlow.app /Applications/PaneFlow.app`
4. Write `{"agent_panel": {"notify_when_agent_waiting": "PrimaryScreen"}}` to `~/.paneflow/paneflow.json`, merging if the file exists by then.
5. Open it and resume the sessions with `claude --resume`.
6. Note the date, base tag and commit below.

Installed on: 

## Rebase onto a new release

Base tag: v0.20.0

1. `git fetch upstream --tags`
2. `git rebase --onto <new-tag> <base tag> fork`, where `<base tag>` is the tag on the "Base tag" line above.
3. Fix any broken hook point.
4. Run the gate:
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets --locked -- -D warnings`
   - `cargo nextest run --workspace --locked --profile ci`
5. Update the base tag line above to `<new-tag>`.

## Known upstream failures

None at v0.20.0.

## Troubleshooting

If the dots are missing, check `TMPDIR` and `ZTS_STATE_DIR` in PaneFlow's environment. PaneFlow's worker and the Claude processes must see the same state folder.
