# PaneFlow fork

## What the fork changes

This fork shows Jan's six Claude Code statuses as coloured badges in the PaneFlow sidebar: 🔵 working, 🟡 waiting, 🟢 done, 🟣 background, 🔴 error, ⚪ new. The dots are read from the state files written by the `zed-thread-status` hook, in `${ZTS_STATE_DIR:-${TMPDIR:-/tmp}/zed-thread-status}`. The fork code lives in `crates/paneflow-fork/` (including `last_dots.rs`, `links.rs`, `jira.rs`, `text.rs` and `transcript.rs`), `src-app/src/app/sidebar/fork_dot.rs`, `src-app/src/app/sidebar/fork_chips.rs`, `src-app/src/app/fork_claude_tab.rs`, `src-app/src/app/fork_resume.rs`, `src-app/src/app/fork_links.rs`, `src-app/src/app/fork_branch_links.rs`, `src-app/src/app/fork_jira.rs`, `src-app/src/app/fork_jira_rail.rs`, `src-app/src/app/ipc_handler/fork_link.rs`, `src-app/src/settings/tabs/fork_jira.rs`, the tool manifests `mcps/paneflow/tools/link_jira_issue.json` and `link_pull_request.json`, and the skill `skills/paneflow-links/`. Every other change to upstream code is a hook point listed below. The fork never installs upstream updates. The design and the implementation plan are in `docs/fork/`.

Each Claude conversation can link Jira issues and GitHub pull requests. Claude links them through two MCP tools, `link_jira_issue` and `link_pull_request`, which the `paneflow-links` skill tells it to use, and the app sends them as `fork.link`. A conversation that enters a worktree on a branch named for an issue, or with an open pull request, gets those links from the branch after each turn. The tab row shows the links as chips: the Jira chip reads the key, or `KEY +n` for several, and the PR chip reads `#n`. A pull request link is accepted only on `github.com` and the hosts gh is logged into, for the app and for each Space. Those hosts are read once at startup, so a Space added, or a gh login made, while the app runs needs a restart before its pull request links are accepted. A click opens the dropdown or the browser, and the cross removes a link for good. The Jira rail, toggled with `Cmd+Option+J` or the title-bar button, lists the issues matching the saved JQL. A click on an issue opens or selects its Claude tab, and a drag onto a project row opens a new one there, first message included. Settings > Jira holds the site, email, token, JQL and message template. The token lives in the system credential store through GPUI, or comes from `PANEFLOW_JIRA_API_TOKEN`, used only while `PANEFLOW_JIRA_SITE` names the saved site (so a rewritten `jira.json` cannot send it elsewhere), and which no pane and no other process the app starts inherits.

The fork keeps seven files in the PaneFlow home, all under `<home>/fork/`. The worker writes `last-dots.json`, which holds each Claude session's last dot. The app writes the rest. `waiting.json` lists the conversations that wait for their tab to be opened. `carried.json` holds the status a resumed conversation still shows until Claude does something new, so that status survives another restart. `links.json` holds each conversation's Jira and PR links and the values the user dismissed. `jira.json` holds the Jira settings, never the token. `jira-cache.json` holds the last good issue list and the details of the linked Jira keys; pull request details stay in memory. `ui.json` holds whether the Jira rail is open.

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
| `crates/paneflow-serve/src/state.rs` | `SessionEntry::follow_fork_dot` (second change) | Records the followed dot as the Claude session's last dot, for the saved `last-dots.json` |
| `crates/paneflow-serve/src/state.rs` | `WorkerState::rebuild_from_home` | Reads each rebuilt session's dot and adopts its verdict before the first derive, so a restart records, notifies and counts nothing |
| `crates/paneflow-serve/src/state.rs` | `WorkerState::derive` | Re-reads the dot before each verdict, so a Claude that exited to its shell drops the dot |
| `crates/paneflow-serve/src/server.rs` | `Worker::publish` | Puts `fork_dot` on each event frame |
| `crates/paneflow-serve/src/worker.rs` | `open_with_build_id` | Sets the state folder before the rebuild, and sweeps when a state file changes |
| `crates/paneflow-serve/src/worker.rs` | `open_with_build_id` (second change) | Starts the writer that saves each session's last dot to `<home>/fork/last-dots.json` |
| `crates/paneflow-serve/src/state.rs`, `crates/paneflow-serve/src/worker.rs` | `mod tests`: the tests after `a_program_that_declares_nothing_and_sends_no_hook_counts_nothing`, and `a_dot_file_write_is_broadcast` with its `projection_broadcasts` helper | The fork's worker tests |
| `crates/paneflow-serve/src/server.rs` | `mod tests` (new) | Tests that event frames carry `fork_dot` |
| `src-app/Cargo.toml` | `[dependencies]` | The desktop uses the fork crate |
| `src-app/src/app/host_agents.rs` | `HostAgentRow`, field `fork_dot` | Carries the worker's dot on the row |
| `src-app/src/app/host_agents.rs` | `row_from_snapshot`, `row_from_event` | Read `fork_dot` from snapshot entries and event frames; some dot changes arrive only in snapshots |
| `src-app/src/app/host_agents.rs` | `projected_session` | Copies the row's dot into the session |
| `src-app/src/app/host_agents.rs` | `mod tests`: `row_from_snapshot_reads_fork_dot`, `row_from_event_reads_fork_dot` | Fork tests |
| `src-app/src/ai_types.rs` | `AgentSession`, field `fork_dot`, `AgentSession::new` | The session holds the dot |
| `src-app/src/ai_types.rs` | `AgentSession`, fields `fork_remembered` and `fork_resumed`, `AgentSession::new` | `fork_remembered` marks a session that stands for a conversation waiting for its tab to open, never live; `fork_resumed` marks one that keeps the earlier status of a conversation PaneFlow has resumed, until Claude acts |
| `src-app/src/workspace/mod.rs` | `Workspace`, field `fork_waiting`, `Workspace::build` | Holds the remembered sessions of the workspace's waiting tabs, keyed by `fork_waiting_key`; kept apart from `agent_sessions`, which upstream reaps |
| `src-app/src/app/sidebar/meta.rs` | `tab_row_agent_summary`, `folder_row_agent_summary` | Read `fork_resume::sidebar_sessions` (live sessions, each idle one replaced by its surface's resumed entry while that stands, then the remembered ones whose surface runs nothing) in place of `agent_sessions.values()` |
| `src-app/src/app/ipc_handler/surface_methods.rs` | `build_fleet_rows` | Puts the session's `fork_dot` (null without a dot) on each hooked row of `fleet.list`, which `paneflow ps --json` prints |
| `src-app/src/app/ipc_handler/surface_methods.rs` | `mod tests`: `build_fleet_rows_puts_the_fork_dot_on_hooked_rows` | Fork test |
| `src-app/src/app/sidebar/agents.rs` | `AgentRank::of` | A read, finished session with a dot ranks `Idle`, not `NoStatus` |
| `src-app/src/app/sidebar/agents.rs` | `mod tests`: `a_read_session_with_a_dot_ranks_idle` | Fork test |
| `src-app/src/app/sidebar/agents.rs` | `AgentRank::of` (second change) | A remembered session ranks by its saved dot (`fork_dot::remembered_rank`) before anything else |
| `src-app/src/app/sidebar/mod.rs` | module list, `mod fork_dot` | Declares the fork's sidebar module |
| `src-app/src/app/sidebar/meta.rs` | `SidebarAgentSummary`, field `fork` | Carries the winning badge (`ForkMark`) to the row's lane and status group |
| `src-app/src/app/sidebar/meta.rs` | `sidebar_agent_summary` | Collects each session as a `fork_dot::Ranked` (dot, rank, runtime, remembered flag) and lets `fork_dot::summary` decide any row that holds a dot: everything ranks in one urgency order, the more urgent PaneFlow rank winning a tie of levels before the dot does. A winning dot is drawn even when idle (⚪, or 🟢 once seen), with state `Finished` as a placeholder that is never drawn. A remembered winner never reports `Thinking`, upstream's "working now": a Stopped one carries the same `Finished` placeholder, so no title shimmer or spinner clock runs for it; a winning other agent gets PaneFlow's badge for its own rank and count. A row without a dot keeps PaneFlow's own summary |
| `src-app/src/app/sidebar/lane.rs` | `infer_lane` | An open pull request wins over an idle dot; any other dot wins over it, as PaneFlow's status does |
| `src-app/src/app/sidebar/lane.rs` | `render_lane` | Draws the status badge (`fork_dot::render_badge`) in place of PaneFlow's spinner or badge whenever the summary carries one, on tab rows and workspace rows |
| `src-app/src/app/sidebar/lane.rs` | `STATUS_BADGE_HEIGHT`, `STATUS_BADGE_PADDING_X`, `STATUS_BADGE_RADIUS`, `STATUS_BADGE_TINT_DARK`, `STATUS_BADGE_TINT_LIGHT` | `pub(super)`, so `fork_dot::render_badge` draws with upstream's status badge geometry |
| `src-app/src/app/sidebar/status_groups.rs` | `tab_group_status` | `fork_dot::mark_group` places a fork mark first: an idle one in the Idle group, a Stopped one in the Working group, since its summary never says `Thinking` |
| `src-app/src/app/sidebar/agents_section.rs` | `AgentRow`, field `fork`, `agent_rows` | The Agents section row carries its session's `fork_dot::Badge` |
| `src-app/src/app/sidebar/agents.rs` | `agent_candidates` | Lists a waiting conversation: the skip and the session loop go through `fork_resume::has_sidebar_sessions` and `keyed_sidebar_sessions` |
| `src-app/src/app/sidebar/agents.rs` | `awaiting_agent_surfaces` | A remembered row never counts as awaiting you (`fork_resume::is_remembered_candidate`), so the jump-to-next-waiting never lands on it |
| `src-app/src/app/sidebar/agents_section.rs` | `agent_rows` | Looks the session up through `fork_resume::sidebar_session`, which finds a remembered one |
| `src-app/src/app/sidebar/agents_section.rs` | `mod tests`: `agent_candidates_list_a_waiting_conversation`, `a_waiting_conversation_row_carries_its_remembered_badge`, `a_resumed_conversation_has_one_row`, `a_remembered_needs_you_row_never_raises_attention`, `a_live_needs_you_row_still_raises_attention_beside_a_remembered_one`, and `remembered_and_live_working_rows`, `AgentRowClock`, `agent_row_wakes`, `a_remembered_working_row_keeps_its_group_but_never_shimmers_or_says_working`, `a_live_working_row_still_shimmers_and_says_working` | Fork tests |
| `src-app/src/app/sidebar/agents_section.rs` | `render_agent_status` | Draws the row's badge in place of the spinner, the badge or `No status`, idle rows included |
| `src-app/src/app/sidebar/agents_section.rs` | `render_agent_row` | A remembered row's title never shimmers (`fork_dot::is_remembered`), so it never keeps the spinner clock ticking; it keeps its rank and its Working group |
| `src-app/src/app/sidebar/agents_section.rs` | `agent_row_label` | A remembered row speaks its badge's tooltip (`fork_dot::spoken_state`) in place of upstream's live state, so a Stopped row is never announced as working now |
| `src-app/src/app/sidebar/tab_row.rs` | `mod tests`: `working_claude_lane`, `TabTitleClock`, `tab_title_wakes`, `a_remembered_working_tab_neither_shimmers_nor_wakes_the_clock`, `a_live_working_tab_still_shimmers_and_wakes_the_clock` | Fork tests |
| `src-app/src/app/sidebar/space_switcher.rs` | `render_attention_mark` | `fork: None` on its summary; the hidden-space button keeps PaneFlow's glyphs |
| `src-app/src/app/sidebar/meta.rs`, `lane.rs`, `status_groups.rs`, `tab_row.rs`, `agents_section.rs` | `mod tests`: `fork: None` on the existing summary and row literals | The new field |
| `src-app/src/app/sidebar/meta.rs`, `lane.rs`, `status_groups.rs`, `agents_section.rs` | `mod tests`: `a_summary_of_only_seen_green_is_an_idle_mark`, `an_open_pr_wins_over_an_idle_mark_but_not_over_a_working_one`, `an_idle_mark_goes_to_the_idle_group`, `the_agents_section_draws_a_dot_for_a_claude_row` | Fork tests |
| `src-app/src/app/mod.rs` | module list | Declares `fork_claude_tab` |
| `src-app/src/app/mod.rs` | module list (second change) | Declares `fork_resume` |
| `src-app/src/app/sidebar/workspace_row.rs` | `open_new_tab` listener | The project row's `+` calls `open_claude_tab` in place of `open_pane_palette` |
| `src-app/src/app/sidebar/status_groups.rs` | `open_new_tab_in` | Same swap for the status-group `+` |
| `src-app/src/app/pane_palette.rs` | `pane_palette_set_error` | `pub(crate)`, so `open_claude_tab` can report a hidden Claude Code |
| `src-app/src/update/checker.rs` | `check_github_release`, `mod tests`: `a_fork_build_never_reports_an_update` | Returns `UpToDate` first when `paneflow_fork::UPDATES_DISABLED`, so the fork never fetches or installs an upstream release |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, before `load_session` | Sets the `ForkResume` global from `<home>/fork/waiting.json`, `<home>/fork/last-dots.json` and `<home>/fork/carried.json`, the fork's only reads of them |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, the `observe_self` closure | Calls `fork_release_shown` after `sync_terminal_visibility`, so a held resume goes back in the queue once its tab is shown |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, after `plan_conversation_restore` | Calls `fork_prune_waiting`, which keeps on the waiting list, and in `carried.json`, only the conversations a restored pane still has to resume |
| `src-app/src/app/conversation_restore.rs` | `drain_conversation_restore`, the `DrainStep::Write` arm | Computes `live_conversation_owner` first and keeps it in `owner`, which the upstream `match` now reads. Only without a live owner does `fork_hold_conversation` run, and when it returns `true` the arm moves on without writing. It returns `true` for a pane whose own agent already runs: its conversation runs live, or the host sees an agent in the pane's session, on the session's host row or as the pane's host-confirmed `detected_agent` (its restore is cleared as a surviving session's is, and its conversation leaves the waiting list), for a hidden pane whose conversation another view runs live (marked AlreadyResumed with that view's location, before `host_agents` may know it), and for a ready resume whose tab is hidden, which it parks; it never parks a pane that was typed into. Any other outcome first calls `fork_conversation_resumed`, which takes the conversation off the waiting list before `mark_conversation_live_owner` can forget it, and notifies when it did so that a remembered badge ends on the next frame. Without a live owner, `fork_mark_resumed` runs right after `write_conversation_resume`: when the resume was typed into a Claude conversation whose saved status (its last dot, or the status carried from an earlier restart when that dot is ⚪ new or missing) is not ⚪ new, the tab keeps that status as an outlined badge, and `carried.json` keeps it, until Claude acts, crashes or exits; an offered resume or a saved idle drops both and shows the live badge at once |
| `src-app/src/app/event_handlers/mod.rs` | `handle_terminal_event`, the `HostLinkResolved` arm | Calls `fork_adopt_kept` after `refresh_owned_sessions`. GPUI delivers the event after `conversation_host_attached` has run in the same update, so a kept session that `rearms_on_reattach` queued gets its resumed entry: the carried status shows outlined until Claude acts, as after a typed resume |
| `src-app/src/app/event_handlers/mod.rs` | `handle_terminal_event`, the `AgentSessionChanged` arm | Calls `fork_agent_session_changed` after `save_session`: a conversation that any pane starts live leaves the waiting list, so a later reattach never types its resume into the running agent |
| `src-app/src/terminal/view/conversation.rs` | `conversation_host_attached` | The `AwaitingHost` guard calls `fork_resume::rearms_on_reattach`. A kept session whose conversation is on the waiting list, that is not a duplicate and whose `detected_agent` is unset, settles and resumes instead of being assumed to run. With `detected_agent` set, confirmed or restored from the saved layout, the agent is assumed to run as upstream assumes: the restore is cleared and the conversation leaves the waiting list. When a kept session assumed to run has a status carried for its conversation, `rearms_on_reattach` queues the surface for `fork_adopt_kept`; it never types and never re-arms |
| `src-app/src/terminal/view/conversation.rs` | `drop_conversation_restore` | New, `pub(crate)`: clears a pending restore the way `conversation_host_attached` does for a surviving session, so `fork_hold_conversation` never types into a pane whose own agent runs |
| `src-app/src/terminal/view/conversation.rs` | `mod tests`: `fork_waiting_on`, `a_reattached_pane_whose_conversation_waits_still_resumes`, `a_disabled_restore_never_rearms_on_reattach`, `a_reattached_duplicate_of_a_waiting_conversation_never_rearms`, `a_reattached_pane_that_restores_its_agent_never_rearms_and_leaves_the_list` | Fork tests |
| `src-app/src/app/mod.rs` | module list (third change) | Declares `fork_links` |
| `src-app/src/main.rs` | `PaneFlowApp`, field `fork_links` | Holds the per-conversation links store |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, right after `load_config` | Calls `fork_branch_links::trust_gh_hosts` with the loaded config, before `links.json` is decoded: it locates gh's `hosts.yml` (`GH_CONFIG_DIR`, then `XDG_CONFIG_HOME/gh`, then `AppData/GitHub CLI` on Windows, then `~/.config/gh`) from PaneFlow's environment and from each Space's subprocess env (`space_env::subprocess_env`, falling back to PaneFlow's environment for every key the Space does not set), reads each distinct file synchronously on the bootstrap path, only when it is a regular file and at most 64 KiB of it, decoded lossily, and adds `GH_HOST` (PaneFlow's own, as the Space allowlist does not pass it), so pull request links are accepted on those hosts and `github.com` only. A Space added while the app runs needs a restart for its hosts |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, the struct literal | Loads `<home>/fork/links.json` into `fork_links`, the fork's only read of it |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, after `fork_prune_waiting` | Calls `fork_links_seed`, which records each pane's conversation and drops links of conversations no pane records or waits for |
| `src-app/src/app/event_handlers/mod.rs` | `handle_terminal_event`, the `AgentSessionChanged` arm (second change) | Calls `fork_links_note_terminal` after `fork_agent_session_changed`: lands a held launch link on the pane's conversation and carries links over when a pane starts a new conversation |
| `src-app/src/app/ipc_handler/mod.rs` | module list, `mod fork_link`; `handle_ipc`, the `"fork.link"` arm | Declares the fork's IPC module and routes `fork.link` to `fork_handle_link` |
| `src-app/src/app/ipc_handler/gates.rs` | `capabilities_value` | Lists `fork.link` among the methods |
| `crates/paneflow-mcp/src/tools.rs` | `tool_specs`, `dispatch_call`, `link`, `LinkJiraArgs`, `LinkPullRequestArgs`, `mod tests` | The `link_jira_issue` and `link_pull_request` tools, with their tests; the fixture test indexing `tools[6]` counts the two new tools |
| `crates/paneflow-mcp/src/bridge.rs` | `Bridge::fork_link` (new) | Sends `fork.link` to the app with the calling session |
| `crates/paneflow-mcp/src/mcp.rs` | `INSTRUCTIONS` | One sentence naming the two link tools |
| `crates/paneflow-mcp-install/src/integrations.rs` | `EMBEDDED_SKILLS`, `install_skills`, `remove_skills`, `skill_path`, `named_skill_record`, `versioned_skill`, `write_named_skill_record`; `mod tests`: `the_links_skill_is_installed_next_to_the_conductor_skill` | Installs and removes every embedded skill, the conductor skill and `paneflow-links`, each with its own version line and record; the conductor-named helpers stay for the tests |
| `src-app/src/app/mod.rs` | module list (fourth change) | Declares `fork_jira` |
| `src-app/src/main.rs` | `PaneFlowApp`, field `fork_jira` | Holds the Jira settings, connection, cache and the Settings > Jira inputs |
| `src-app/src/app/bootstrap.rs` | `PaneFlowApp::new`, the struct literal (second change) | Loads `<home>/fork/jira.json`, `<home>/fork/jira-cache.json` and `<home>/fork/ui.json` (whether the Jira rail is open) into `fork_jira`, the fork's only reads of them, creates its inputs, and starts the Jira token read: the environment token when launch captured `PANEFLOW_JIRA_API_TOKEN` and `PANEFLOW_JIRA_SITE` names the saved site, otherwise the keychain read when the saved site is valid |
| `src-app/src/app/window.rs` | `SettingsSection`, variant `ForkJira` | The Settings > Jira section |
| `src-app/src/settings/chrome.rs` | `NAV_GROUPS` ("Integrations"), `section_title`, the body `match` of the settings page | Lists Jira in the Integrations group and draws it with `render_fork_jira_content` |
| `src-app/src/settings/search.rs` | `section_copies`, `section_headers`; `mod tests`: `every_section_matches_the_empty_query` | Settings search finds the Jira rows; the test lists the new section |
| `src-app/src/settings/tabs/mod.rs` | module list | Declares `fork_jira` |
| `src-app/src/settings/tabs/agents.rs` | `editor_row` | `pub(crate)`, so the Jira section uses the agent-profile editor's rows |
| `src-app/src/widgets/text_input.rs` | `TextInput`, field `masked`, `TextInput::new`; `masked` (new); `exposed_content` (new); `copy_selection`, `cut`; `text_for_range`, `character_index_for_point`; `TextElement::prepaint`; `render` | The masked mode of the Settings > Jira API token field; nothing else uses it. A masked field draws one ASCII `*` per byte of its content, so the caret, selection, marked-range and hit-test byte offsets hold unchanged, and reports the same stars as its accessibility value, under the `PasswordInput` role instead of `TextInput`, and to input-method queries (`character_index_for_point` compares the painted line with the stars). Copy and cut do nothing; only `value()` returns the content |
| `src-app/src/widgets/text_input.rs` | `index_for_mouse_position` | Snaps the hit-tested offset down to a character boundary of the content, so a click between the stars of a multi-byte character never puts the caret inside it, where the next keystroke would panic |
| `src-app/src/widgets/text_input.rs` | `mod tests`: `painted_input` (now through `painted`), `painted`, `painted_masked_input`, `type_and_redraw`, `accessible_value`, `accessible_role`, `clipboard_text`, `painted_text`, `whole_text_for_input_methods`, `a_masked_input_draws_one_star_per_byte`, `a_masked_input_reports_stars_to_accessibility`, `a_masked_input_does_not_copy_or_cut`, `a_masked_input_answers_input_methods_with_stars`, `a_click_between_the_stars_of_one_character_lands_on_its_start`, `an_unmasked_input_is_unchanged` | Fork tests |
| `crates/paneflow-host/src/env.rs` | `INHERITED_AGENT_SESSION_ENV` | Lists `PANEFLOW_JIRA_API_TOKEN`, so a token in PaneFlow's own environment is stripped from every pane, agent and child env (host and app spawns, the spawn-env retain, `is_forbidden_child_env_key`); the app captures it at launch and removes it from its own environment (`launch.rs`) |
| `src-app/src/launch.rs` | `desktop_logger` (new), `REQUEST_BYTE_DUMP_TARGETS` (new), `run`; `mod tests`: `no_log_filter_turns_on_the_request_byte_dump` | Builds the desktop logger from `RUST_LOG` or the default, then caps `ureq_proto` and `ureq_proto::util` at Debug, never raising them, so no filter turns on ureq-proto's trace-level dump of request bytes, which carries the Jira `Authorization` header |
| `src-app/src/launch.rs` | `run` (second change), right after `scrub_claudecode_env_before_threads` | Calls `fork_jira::take_env_token_before_threads` before any thread starts: it reads `PANEFLOW_JIRA_API_TOKEN` and `PANEFLOW_JIRA_SITE` (normalized, and left in the environment as it is no secret) once into the process-wide values `ForkJira` reads, and removes the token from the process environment, so no process the app starts (host, worker, `gh`, `git`) inherits it |
| `src-app/src/app/sidebar/mod.rs` | module list, `pub(crate) mod fork_chips` | Declares the tab chips module; `pub(crate)` so `ForkLinks` can hold its `ChipMenu` |
| `src-app/src/app/sidebar/tab_row.rs` | `render_tab_row` | Builds the tab's chip line (`fork_tab_chip_line`), wraps the title in its probe (`TabChipLine::title`) and hands the title row and the diffstat to `TabChipLine::line`, which places the chips, then the diffstat, right-aligned in the width the row leaves: a long title truncates before the chips do, the chips shrink to a count below a minimum title, and nothing reaches under the status badge or the close button. A tab without links keeps upstream's layout |
| `src-app/src/app/workspace_ops/mod.rs` | `dismiss_transient_surfaces` | Closes the tab chip dropdown (`fork_links.chip_menu`) with every other transient menu |
| `src-app/src/app/workspace_ops/git_watch.rs` | the 30 s git poll, after `refresh_pull_requests` | Calls `fork_refresh_links`, which refetches the Jira details of every key a tab shows, the PR details of every PR it shows, re-follows the branch of each live conversation, and refreshes the open Jira rail's issue list once it is 5 minutes old |
| `src-app/src/app/mod.rs` | module list (fifth change) | Declares `fork_branch_links` |
| `src-app/src/app/ipc_handler/agent_frames.rs` | `apply_projected_agent_metadata`, after `apply_conversation_signal`; `is_interrupt_lifecycle_event` | Calls `fork_agent_frame`, which on a turn's Stop reads the transcript's latest `cwd` off-thread and follows that folder's branch; `is_interrupt_lifecycle_event` is `pub(super)` so the fork's frame hook skips an interrupt as the Stop arm does |
| `src-app/src/app/mod.rs` | module list (sixth change) | Declares `fork_jira_rail` |
| `src-app/src/app/actions.rs` | `actions!` | Adds `ToggleForkJiraRail` |
| `src-app/src/keybindings/registry.rs` | `ACTIONS` | Registers `toggle_fork_jira_rail` ("Toggle Jira issues rail") in the Agents group |
| `src-app/src/keybindings/defaults.rs` | `DEFAULTS` | Binds `secondary-alt-j` to `toggle_fork_jira_rail` |
| `src-app/src/app/command_palette/catalog.rs` | `COMMANDS` | "Toggle Jira issues", in the Sidebar section while a workspace is shown |
| `src-app/src/app/render.rs` | `render`: the right-rail block, the title bar update, the `on_action` list, the right corner mask, the rail row, the flush-shell rail divider | Takes the Jira rail's animated width; `right_rail_width` is the sum of the two rails' widths, which is the larger one at rest and stays constant while one rail closes as the other opens, so the main panel keeps its place; mounts `render_fork_jira_rail` beside the sessions rail with the same top padding, clipping and fade; listens for `ToggleForkJiraRail`; pushes `fork_jira_open` to the title bar; the corner mask and the divider follow the combined rail width |
| `src-app/src/window_chrome/title_bar.rs` | `TitleBar`, field `fork_jira_open`; `new`; `render_trailing`; `TitleBarEvent::ToggleForkJira` | The `toggle-fork-jira` button (`icons/list-details.svg`, `Jira issues`), built like the Changes dock toggle and placed before it, tinted while the rail is open |
| `src-app/src/app/event_handlers/mod.rs` | `handle_title_bar_event`, the `ToggleForkJira` arm | Calls `fork_toggle_jira_rail` |
| `src-app/src/app/sessions_sidebar.rs` | `open_sessions_sidebar_for_pane` | Calls `fork_close_jira_rail` before it opens, so one right rail shows at a time |
| `src-app/src/terminal/shell.rs` | `resolve_default_shell` | `pub(crate)`, so a Claude tab started from a Jira issue references `PANEFLOW_FORK_FIRST_MESSAGE` in the syntax of the shell its pane spawns, and only in a shell `fork_claude_tab::first_message_quoting` knows; any other shell starts plain Claude |
| `src-app/src/app/sidebar/workspace_row.rs` | `render_workspace_row`, the `ws-drop-{ws_id}` element | Takes the sidebar's drop colour while a Jira issue (`ForkJiraIssueDrag`) is dragged over it, and on the drop calls `fork_start_issue` with `IssueTarget::Workspace`, which always opens a new Claude tab in that project |
| `crates/paneflow-host/src/env.rs` | `LAUNCH_ONLY_ENV`, `is_launch_only_env_key` (new) | Name `PANEFLOW_FORK_FIRST_MESSAGE`, a variable a pane's shell receives but no session record keeps |
| `crates/paneflow-host/src/host.rs` | `SessionHost::create` | The manifest's `launch.env` leaves the launch-only keys out, so an issue's first message never reaches the host's on-disk session record, a session listing or a respawned generation; the shell still gets it through `launch_env` |
| `crates/paneflow-host/src/host/tests.rs` | `a_launch_only_variable_reaches_the_shell_but_never_the_session_record` (new) | Fork test |

### Claude permissions

Allow `mcp__paneflow__link_jira_issue` and `mcp__paneflow__link_pull_request` in Claude's permissions, or Claude asks before each link. The tools only change the calling pane's own tab.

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

Manual check on a separate home, `PANEFLOW_HOME=$HOME/.paneflow-fork-dev`, which leaves `~/.paneflow` and the installed app alone.

Before you start:

- A fresh home sends no notifications, because `agent_panel.notify_when_agent_waiting` defaults to `Never`. Switch them on in the dev home, merging into its `paneflow.json` if it exists:

  ```bash
  mkdir -p "$HOME/.paneflow-fork-dev"
  config="$HOME/.paneflow-fork-dev/paneflow.json"
  if [ -s "$config" ]; then
    jq '.agent_panel.notify_when_agent_waiting = "PrimaryScreen"' "$config" > "$config.new" && mv "$config.new" "$config"
  else
    printf '%s\n' '{"agent_panel":{"notify_when_agent_waiting":"PrimaryScreen"}}' > "$config"
  fi
  ```

- Claude's global hooks stay as they are. At launch the dev app's worker finds the official app's `_paneflow_managed` hooks in `~/.claude/settings.json` and tries to adopt them for the dev home. It refuses before it writes anything, because they belong to `~/.paneflow` and `~/.paneflow/bin/paneflow-ai-hook` exists (`refuse_foreign_owner` in `crates/paneflow-mcp-install/src/integrations.rs`). The worker logs a `claude-code integration refresh failed: … belongs to the Paneflow home …` warning, which is expected. The dots still work: `~/.paneflow/bin/paneflow-ai-hook.sh` reports to the host named by the pane's `PANEFLOW_HOST_ENDPOINT`, which in a dev pane is the dev app's host. Do not run `paneflow integrations install <runtime> --force` from the dev app: `--force` is the one way to point the hooks at `~/.paneflow-fork-dev/bin`.

Then open the bundle:

```bash
open -n --env PANEFLOW_HOME=$HOME/.paneflow-fork-dev dist/PaneFlow.app
```

Check resume and badges:

1. `+` on a project starts Claude Code directly, and `Cmd+Option+T` still opens the picker.
2. Three Claude tabs end up Done, Needs you and Working, shown as filled badges on the tab, folded project and Agents rows.
3. Quit with "Stop everything and quit", then reopen. The tab on screen resumes at once and keeps its outlined badge until you send Claude a message. The others show outlined Done, Needs you and blue "⚠ Stopped" badges, with no notification. Opening one resumes it, and it too keeps its outlined badge until you send Claude a message; then the live badge takes over. Quit with "Stop everything and quit" again before sending one, and the badges come back the same. Also open one within the first two seconds.
4. Quit with "Keep sessions running" while one tab still waits, then reopen. It still waits with its badge, and opening it resumes it. A tab that was resumed after a "Stop everything" restart and has had no message since keeps its outlined badge across the Keep restart, until you send Claude a message.
5. Close a waiting tab and restart. It does not come back.
6. In the light theme, and with a narrow sidebar and long titles, the badges are readable and whole.
7. Afterwards, `grep -c paneflow-fork-dev ~/.claude/settings.json ~/.claude.json` prints `0` for both files.

If the last check does not print `0`, restore the hooks before you delete `~/.paneflow-fork-dev`. Run this from a terminal outside the dev app:

```bash
env -u PANEFLOW_HOME /Applications/PaneFlow.app/Contents/MacOS/paneflow integrations install claude-code --force
```

## Switch-over

Ask Jan first, then do it together.

1. In the official app, quit with "Stop everything and quit".
2. `mv /Applications/PaneFlow.app ~/Applications/PaneFlow-official.app` keeps the official app for rollback.
3. `cp -R dist/PaneFlow.app /Applications/PaneFlow.app`
4. Write `{"agent_panel": {"notify_when_agent_waiting": "PrimaryScreen"}}` to `~/.paneflow/paneflow.json`, merging if the file exists by then.
5. Open it. Each Claude conversation resumes when its tab is opened, and one that was waiting at the quit shows its remembered badge until then. The very first start shows ⚪ Idle for every waiting tab, because the previous worker saved no last dots.
6. Note the date, base tag and commit below.

Installed on: 2026-12-22, base tag v0.20.0, commit bfc17c14 (Jira issues and pull requests), built with runtime_shaders, followed by `paneflow integrations install claude-code` for the link tools and the `paneflow-links` skill. The previous build, commit 786940a2 (resume-on-open and badges), is kept at `~/Applications/PaneFlow-fork-previous.app`.

## Rebase onto a new release

Base tag: v0.20.0

`<base tag>` below is the tag on the "Base tag" line above.

1. `git fetch upstream --tags`
2. Dry-run first. This lists the files that will conflict without touching the work tree:

   ```bash
   git merge-tree --write-tree --name-only --merge-base=<base tag> <new-tag> fork
   ```

   It prints the merged tree id, then one conflicted file per line, and exits 1 when anything conflicts. The rebase replays one commit at a time, so it can still stop in a file the dry run did not list. `--merge-base` needs git 2.40 or later. On git 2.38 or 2.39, drop it: when `<new-tag>` descends from `<base tag>`, git finds the same merge base itself.
3. `git rebase --onto <new-tag> <base tag> fork`
4. Fix any broken hook point, using the table above. Upstream `main` deleted `src-app/src/app/sidebar/status_groups.rs` in 968ac47a (EP-005, the activity view in `src-app/src/app/activity.rs` and `src-app/src/app/layout_pins/activity.rs` replaces the status grouping). At the first base that contains it, the `tab_group_status` and `open_new_tab_in` hook points and their tests go with the file: decide with Jan where an idle or Stopped mark belongs in the activity view and where the status group's `+` starts Claude Code, then update their rows in the table.
5. Re-check these invariants of the resume and badge code after every rebase:

   1. Every typed resume goes through the drain's Write arm (`drain_conversation_restore`).
   2. The `AwaitingHost` arm of `conversation_host_attached` still means "a kept session is assumed to run".
   3. `visit_surfaces` matches `sync_terminal_visibility`'s shown-workspace and active-tab rule.
   4. `RestorePhase::Ready` survives while a pane is parked.
   5. The serde shape of `AgentSessionRef` is unchanged. A change silently empties `waiting.json`, and conversations stop waiting across Keep restarts.
   6. The `0x4000_0000` key band (`FORK_WAITING_KEY_BAND`) stays clear of upstream's session keys.
   7. When `status_groups.rs` goes, `open_new_tab_in`'s hook must move.
   8. `fork_mark_resumed` runs only where a resume is typed.
   9. `TerminalEvent::HostLinkResolved` is still emitted in the same update that calls `conversation_host_attached`, so `fork_adopt_kept` sees what `rearms_on_reattach` queued.
   10. `TerminalEvent::AgentSessionChanged` still fires on every recorded-conversation change, because `fork_links_note_terminal` and `fork_agent_session_changed` depend on it.
   11. `apply_projected_agent_metadata` still sees Stop with `transcript_path`, which `fork_agent_frame` reads to follow the branch.
   12. `capabilities_value` still lists `fork.link`.

6. If `git diff <base tag> <new-tag> -- native/libghostty/manifest.toml` shows the pin moved, run `scripts/fetch-libghostty.sh` again.
7. Once the base has `scripts/check-source-hygiene.sh`, run `bash scripts/check-source-hygiene.sh` and keep its allowlist up to date. It refuses documentation outside its prose files and comments in code and configuration. Add `FORK.md` and `docs/fork/` to its allowlist (on upstream `main` today, the `prose_files` set and the `prose_prefixes` tuple), and add that change to the table as a hook point.
8. Run the gate. On this Mac, without Xcode:

   ```bash
   cargo fmt --check
   cargo clippy --workspace --exclude paneflow-app --all-targets --locked -- -D warnings
   cargo clippy -p paneflow-app --all-targets --locked --features gpui_platform/runtime_shaders -- -D warnings
   ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run --workspace --exclude paneflow-app --locked --profile ci
   ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run -p paneflow-app --locked --profile ci --features gpui_platform/runtime_shaders
   bash scripts/check-test-wallclock.sh
   ```

   With Xcode installed, the plain workspace forms work: `cargo clippy --workspace --all-targets --locked -- -D warnings` and `ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run --workspace --locked --profile ci`. The empty `ZTS_STATE_DIR` keeps upstream's worker tests off the real state folder, where a live Claude's writes add sweeps that `one_sweep_counts_one_sweep_and_one_snapshot_broadcast_in_worker_status` counts.
9. Update the base tag line above to `<new-tag>` and the "Known upstream failures" below, then commit the change.
10. Push the rewritten branch with `git push --force-with-lease origin fork`. The push goes over SSH, because the HTTPS token lacks the `workflow` scope. Set that up once with `git remote set-url --push origin git@github.com:Creeperface01/paneflow.git`.

## Known upstream failures

`paneflow-ai-hook::integration` gives each reporter spawn an upstream 800 ms budget (`run_reporter`, allowlisted in `scripts/wallclock-allowlist.txt`), and `hand_typed_claude_events_use_the_host_protocol` adds an allowlisted `elapsed < 500 ms` check. On this Mac the first reporter spawn of a run takes about 1.2–1.6 s. With parallel tests, every integration test that spawns it first fails its first try; with `--test-threads 1`, only the first one does. All pass on retry. A FLAKY verdict on those `integration` tests with a passing retry is this flake, and the ci profile still fails the run on it. Rerun the crate alone: `cargo nextest run -p paneflow-ai-hook --locked --profile ci`.

Under heavy load these upstream tests fail too. None of them is fork code. The text-diff and timing tests are allowlisted; the worker tests are not, but their failure is a timing race.

- **`paneflow-ai-hook` `unix_reporter_script_passes_the_same_event_contract`:** an 800 ms budget.
- **`paneflow-textdiff` `ten_thousand_cjk_chars_compare_under_fifty_milliseconds`, `range_changed_over_a_thousand_blocks_stays_under_fifty_microseconds` and `refreshing_a_hundred_line_block_in_a_large_document_stays_under_five_milliseconds`:** debug-build budgets that upstream multiplies by four when `CI` is set. Run them as CI does with `CI=1 cargo nextest run -p paneflow-textdiff --locked --profile ci`.
- **`paneflow-serve` `worker::tests::a_sweep_broadcasts_the_snapshot_only_when_its_content_changed` and `one_sweep_counts_one_sweep_and_one_snapshot_broadcast_in_worker_status`:** they race the worker's 2 s background sweep when a test takes longer than that.
- **`paneflow-serve::worker_lifecycle` `the_worker_owns_the_home_reduces_for_controllers_and_rebuilds_after_a_restart`:** a 2 s rebuild budget.
- **`paneflow-app` `git_command::tests::agent_commits_never_hit_index_lock_while_probes_run`:** no time budget; 500 commits race a probe loop that runs on the same repository, and under load a commit can meet an `index.lock`. It passes alone.
- **`paneflow-app::cli_controller` `the_cli_renders_the_same_session_projection_as_the_app_and_survives_a_worker_restart`:** a 3 s budget.

Rerun the failing crate alone once the load drops: `uptime` shows it.

## Troubleshooting

If the dots are missing, check `TMPDIR` and `ZTS_STATE_DIR` in PaneFlow's environment. PaneFlow's worker and the Claude processes must see the same state folder.

A Dock-launched macOS app does not see `GH_HOST`, `GH_CONFIG_DIR`, `XDG_CONFIG_HOME`, `PANEFLOW_JIRA_API_TOKEN` or `PANEFLOW_JIRA_SITE` exported only in a shell profile (the app adopts only `PATH` from the login shell): set them with `launchctl setenv` or launch PaneFlow from a terminal.
