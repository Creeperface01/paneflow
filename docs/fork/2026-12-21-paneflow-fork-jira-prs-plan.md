# PaneFlow fork: Jira issues and pull requests per session — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** In Jan's PaneFlow fork:
- each Claude tab shows the Jira issues and GitHub PRs of its conversation as chips;
- Claude reports them through two MCP tools and a skill;
- PaneFlow also finds them from the branch Claude works on;
- a right-hand rail lists Jan's assigned Jira issues and starts a Claude tab on one.

**Architecture:**
- **The link model** lives in `paneflow-fork`. It is pure, serde-backed and unit-tested: keys, PR URLs, per-conversation links, the links file, Jira settings and parsing, and the transcript tail scan.
- **The app** (`src-app`) owns the I/O. That covers the links file, the MCP-facing IPC method, `gh` and `git` lookups, the Jira HTTP client with the token from GPUI's credential store, the chips, the rail, and the issue launch.
- **Two new `PaneFlowApp` fields** hold all fork state: `fork_links` and `fork_jira`.
- **Upstream files** only get small hook points, each added to FORK.md's table in the task that makes it.

**Tech Stack:** Rust 1.98.0 (`rust-toolchain.toml`), GPUI (pinned Zed rev, incl. `cx.read_credentials`/`write_credentials`/`delete_credentials`), `ureq` 3 (`json`), `serde`/`serde_json`, `smol`, the `gh` and `git` CLIs, `cargo-nextest`.

**Spec:** `docs/fork/2026-12-21-paneflow-fork-jira-prs-design.md`. It builds on the two earlier fork designs in `docs/fork/` and on `FORK.md`. Executors read the spec and this plan.

## Global Constraints

- **Branch.** Work on the current branch, `dev`, in `~/github/paneflow`. It started equal to `fork` at 7d37675a, and the design commit dfb79e1e is on it. Do not push without Jan's go-ahead.
- **Fork logic lives in fork-owned files:**
  - `crates/paneflow-fork/src/*`;
  - `src-app/src/app/fork_*.rs`, `src-app/src/app/sidebar/fork_*.rs`, `src-app/src/app/ipc_handler/fork_*.rs`, `src-app/src/settings/tabs/fork_*.rs`;
  - `skills/paneflow-links/`;
  - `mcps/paneflow/tools/link_*.json`.

  Every change to any other file is a hook point. Each hook point is added to FORK.md's table (File | Function | Why) in the task that makes it.
- **Code rules.**
  - No comments in Rust, shell or configuration.
  - Nothing declared after `mod tests`.
  - No `elapsed()`-vs-`Duration` assertion in tests.
  - Clap and tool text stays in attributes and JSON, never in `///`.
- **The render thread never blocks.** Fork file reads happen only in the bootstrap path, next to `ForkResume::load`. Every later file write, `git`, `gh`, HTTP and keychain call goes through `smol::unblock`, `cx.background_spawn`, or a GPUI credentials `Task`.
- **Secrets.**
  - The Jira API token lives only in GPUI's credential store, keyed by the site URL with the email as the account, or in the `PANEFLOW_JIRA_API_TOKEN` environment variable.
  - In memory it is wrapped in a type whose `Debug` prints `Secret(..)`.
  - It never appears in a fork file, a log line, an error string, a toast, a process argument, or a pane's environment.
- **Untrusted text.**
  - Claude's values are validated before they are stored or opened:
    - Jira keys match `^[A-Z][A-Z0-9_]+-[1-9][0-9]*$` after uppercasing.
    - PR URLs are canonical `https://<host>/<owner>/<repo>/pull/<n>`.
  - Jira text is only drawn, or passed to Claude through `PANEFLOW_FORK_FIRST_MESSAGE`. It is never typed into a shell.
- **Fork files** live under `<home>/fork/`. They are written with the existing `FileSnapshot` machinery in `src-app/src/app/fork_resume.rs`, made `pub(crate)` there, and read with `paneflow_home::read_regular_string_capped(path, 1 MiB)`:
  - `links.json`;
  - `jira.json` (settings, never the token);
  - `jira-cache.json`;
  - `ui.json`.
- **Exact values from the spec:**
  - default JQL: `assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC`;
  - default first message: `Work on Jira issue {key}: {summary}. Read it with your Jira tools first.`;
  - env var: `PANEFLOW_FORK_FIRST_MESSAGE`;
  - refresh and cache TTL: 5 min;
  - `gh` backoff: 10 min;
  - rail width: 300 px.
- **Commits** use upstream style (`feat(fork): …`, `feat(sidebar): …`), with no `Co-Authored-By` and no AI attribution.
- **Gate for every task.** Run it outside the sandbox, from the repo root:
  ```
  cargo fmt --check
  cargo clippy --workspace --exclude paneflow-app --all-targets --locked -- -D warnings
  cargo clippy -p paneflow-app --all-targets --locked --features gpui_platform/runtime_shaders -- -D warnings
  ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run --workspace --exclude paneflow-app --locked --profile ci
  ZTS_STATE_DIR="$(mktemp -d)" cargo nextest run -p paneflow-app --locked --profile ci --features gpui_platform/runtime_shaders
  bash scripts/check-test-wallclock.sh
  ```
  Task 4 also runs `bash scripts/check-helper-sizes.sh`. FORK.md's "Known upstream failures" lists the upstream flakes; rerun such a crate alone before calling a failure real.
- **Never touch `~/.paneflow` or the running app during development.** Manual runs use `PANEFLOW_HOME=~/.paneflow-fork-dev`.

## Review Focus

1. **A Claude worktree inside the project folder.** `ipsos-elis-hub/.claude/worktrees/<name>` lies under the main checkout's directory. A path-prefix test would call it "shared" and drop its links. Expected: it counts as its own checkout. Test `a_claude_worktree_inside_the_project_folder_is_not_the_shared_checkout`, Task 8.
2. **A Jira summary full of shell syntax** (`"; rm -rf ~ $(whoami) \`id\``, newlines, quotes). Expected: the typed command is the fixed preset command plus one fixed variable reference, and the summary reaches Claude intact. Test `the_typed_command_never_contains_the_message`, Task 10.
3. **A transcript of tens of megabytes**, longer than upstream's 4 MiB read cap. Expected: the working folder is still found, from a bounded tail read. Test `latest_cwd_is_found_in_the_tail_of_a_large_transcript`, Task 8.
4. **A token that expires or is revoked mid-day.** Expected:
   - the rail keeps its cached list and says the token needs replacing;
   - chips keep their keys;
   - no request storm: the next try waits for the 5-min tick.

   Tests `a_401_is_unauthorized_and_never_echoes_the_token`, Task 5, and `an_unauthorized_refresh_waits_for_the_next_tick`, Task 9.
5. **Claude passing slightly-off values.** Examples: a lowercase key, a browse URL instead of a key, a PR URL with `/files` or `#discussion_r1`, or `http://`. Expected: the first three are canonicalised and linked, and `http://` and junk are refused with a plain message. Tests in Task 1 (`parse` cases) and Task 3 (`link_request` errors).

---

### Task 1: The link model

**Files:**
- Create: `crates/paneflow-fork/src/links.rs`
- Modify: `crates/paneflow-fork/src/lib.rs` (module and re-exports; fork-owned)

**Interfaces:**
- Produces, all `pub` and re-exported from `paneflow_fork`:
  - `struct JiraKey(String)`. It serialises as the string.
    - `JiraKey::parse(raw: &str) -> Option<JiraKey>`. It trims and uppercases. It also accepts an `http(s)` URL whose path ends in `/browse/<KEY>`, with an optional query or fragment.
    - `as_str(&self) -> &str`.
  - `struct PrUrl { host, owner, repo, number }`, fields private. It serialises as `url()`.
    - `PrUrl::parse(raw: &str) -> Option<PrUrl>`:
      - accepts `https` only;
      - takes a path `/<owner>/<repo>/pull/<n>` and drops anything after `<n>` (`/files`, `?..`, `#..`);
      - owner and repo are `[A-Za-z0-9_.-]+`;
      - the host is lowercased;
      - `n` is at least 1.
    - Methods: `url(&self) -> String`, `number(&self) -> u64`, `repo(&self) -> &str`.
  - `enum LinkValue { Jira(JiraKey), Pr(PrUrl) }`, serde externally tagged as `{"jira": ".."}` / `{"pr": ".."}`, `Clone + PartialEq + Eq + Hash`.
  - `enum LinkSource { Launch, Claude, Branch }`, serde `snake_case`.
  - `struct Link { pub value: LinkValue, pub source: LinkSource }`.
  - `struct ConversationLinks`. It is `Default + Clone`, with private `links: Vec<Link>`, `dismissed: Vec<LinkValue>` and `folder: Option<String>`. Methods:
    - `add(&mut self, value: LinkValue, source: LinkSource) -> bool`
    - `set_branch(&mut self, values: Vec<LinkValue>) -> bool`
    - `dismiss(&mut self, value: &LinkValue) -> bool`
    - `jira_keys(&self) -> Vec<&JiraKey>`
    - `pull_requests(&self) -> Vec<&PrUrl>`
    - `folder(&self) -> Option<&str>`
    - `set_folder(&mut self, folder: Option<String>) -> bool`
    - `carried(&self) -> ConversationLinks`
    - `is_empty(&self) -> bool`
  - `struct LinkStore`. It is `Default`. Methods:
    - `get(&self, id: &str) -> Option<&ConversationLinks>`
    - `entry(&mut self, id: &str) -> &mut ConversationLinks`
    - `carry_over(&mut self, from: &str, to: &str) -> bool`
    - `retain(&mut self, keep: impl Fn(&str) -> bool) -> bool`
    - `encode(&self) -> String`
    - `decode(text: &str) -> LinkStore`
  - `const LINKS_PER_CONVERSATION_CAP: usize = 32`, `const DISMISSED_CAP: usize = 64`, `const LINKS_CAP: usize = 1000`.
  - `fn links_path_in(home: &Path) -> PathBuf`, which gives `home/fork/links.json`.
  - `fn jira_key_in_branch(branch: &str) -> Option<JiraKey>`. It returns the first `<letters/digits/_>-<digits>` run whose left edge is the start or a non-alphanumeric character and whose right edge is the end or a non-digit, compared case-insensitively.

**Rules the code must keep:**
- **`add` with `Launch` or `Claude`:**
  - it removes the value from `dismissed`;
  - an existing `Branch` link with the same value is upgraded to the new source;
  - an existing non-branch link is kept, and `add` returns `false`;
  - beyond the cap, `add` returns `false`.
- **`add` with `Branch`:** a dismissed value is ignored.
- **`set_branch`:** it drops every `Branch` link, then adds each value that is not dismissed and not already present. It returns whether anything changed.
- **`carried`:** it keeps the `Launch` and `Claude` links and `dismissed`. It has no branch links and no folder.
- **`carry_over`:** it merges `from.carried()` into `to` and never removes `from`.
- **`encode`:** `{"version":1,"conversations":{<id>:{"links":[..],"dismissed":[..],"folder":..}}}`, pretty-printed and sorted by id.
- **`decode`:** bad JSON or an unknown version gives an empty store. Conversations beyond `LINKS_CAP` are dropped. Invalid values are skipped.

- [ ] **Step 1: Write the failing tests** in `links.rs`:
  - `jira_keys_parse_canonically`:
    - `"cxmdev-1683"` → `"CXMDEV-1683"`;
    - `" CXMDEV-1683\n"` → `"CXMDEV-1683"`;
    - `"https://ipsos-cx.atlassian.net/browse/CXMDEV-1683?focusedCommentId=1"` → `"CXMDEV-1683"`;
    - `None` for `"UTF-8x"`, `"CXMDEV-0"`, `"1ABC-2"`, `"CXMDEV"`, `""`.
  - `pull_request_urls_parse_canonically`:
    - `"https://github.com/Owner/elis/pull/491/files#diff"` → `url() == "https://github.com/Owner/elis/pull/491"`, with `number() == 491` and `repo() == "elis"`;
    - the host is lowercased;
    - `None` for `"http://github.com/o/r/pull/1"`, `"https://github.com/o/r/issues/1"`, `"https://github.com/o/r/pull/0"`, `"github.com/o/r/pull/1"`.
  - `a_claude_report_wins_over_a_dismissal_but_a_branch_link_does_not`.
  - `a_branch_link_is_upgraded_by_a_claude_report_and_survives_a_branch_change`.
  - `set_branch_replaces_only_branch_links`.
  - `carry_over_keeps_launch_and_claude_links_and_dismissals_but_no_branch_links`.
  - `the_store_round_trips_and_junk_reads_as_empty`. Use `encode` → `decode`, then decode `"{"`, `"[]"` and `{"version":2}`.
  - `jira_key_in_branch_finds_the_issue`:
    - `"feature/CXMDEV-1683-fix-deploy"` → `CXMDEV-1683`;
    - `"hotfix/cxmdev-12-x"` → `CXMDEV-12`;
    - `"worktree-caddy-no-depends-on"` → `None`;
    - `"fix/UTF-8-names"` → `UTF-8` (Jira verification filters it later);
    - `"main"` → `None`.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-fork --locked -E 'test(/links/)'`. Expected: they fail to compile, because `links` doesn't exist yet.
- [ ] **Step 3: Implement** `links.rs` to the interfaces and rules above, and re-export it from `lib.rs`.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): add the per-conversation link model`

### Task 2: The links store in the app, launch links and carry-over

**Files:**
- Create: `src-app/src/app/fork_links.rs`
- Modify: `src-app/src/app/fork_resume.rs` (fork-owned). `WriteOrder`, `FileSnapshot::issue` and `read_fork_file` become `pub(crate)`.
- Modify (hook): `src-app/src/app/mod.rs`, adding `pub(crate) mod fork_links;`.
- Modify (hook): `src-app/src/main.rs`. `PaneFlowApp` gets the field `fork_links: crate::app::fork_links::ForkLinks`.
- Modify (hook): `src-app/src/app/bootstrap.rs`:
  - next to `ForkResume::load`: `fork_links: ForkLinks::load(paneflow_home::paneflow_home().as_deref())`;
  - after `app.fork_prune_waiting(cx)`: `app.fork_links_seed(cx)`.
- Modify (hook): `src-app/src/app/event_handlers/mod.rs`. In the `AgentSessionChanged` arm, after `fork_agent_session_changed`: `self.fork_links_note_terminal(&terminal, cx);`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Consumes: Task 1's `LinkStore`, `LinkValue`, `LinkSource`, `JiraKey`, `PrUrl`, `links_path_in`.
- Produces:
  - `pub(crate) struct ForkLinks`, with private fields `store: LinkStore`, `path: Option<PathBuf>`, `order: Arc<WriteOrder>`, `last_conversation: HashMap<u64, String>` and `pending_launch: HashMap<u64, LinkValue>`. Tasks 6 and 8 add fields. Methods:
    - `ForkLinks::load(home: Option<&Path>) -> Self`
    - `store(&self) -> &LinkStore`
    - `store_mut(&mut self) -> &mut LinkStore`
    - `hold_launch(&mut self, surface: u64, value: LinkValue)`
    - `note_conversation(&mut self, surface: u64, conversation: Option<&str>) -> bool`
    - `seed(&mut self, surface: u64, conversation: &str)`
    - `snapshot(&self) -> Option<FileSnapshot>`
  - `pub(crate) struct TabLinks { pub conversations: Vec<String>, pub jira: Vec<JiraKey>, pub prs: Vec<PrUrl> }`, built by `pub(crate) fn tab_links(store: &LinkStore, conversations: &[String]) -> TabLinks`. It merges in conversation order and dedupes keeping the first.
  - On `impl PaneFlowApp`:
    - `fork_links_note_terminal(&mut self, terminal: &Entity<TerminalView>, cx: &mut Context<Self>)`. It notes the terminal's conversation id when `conversation_agent() == Some(TerminalAgent::ClaudeCode)` and `None` otherwise, then persists and notifies on change.
    - `fork_links_seed(&mut self, cx: &mut Context<Self>)`.
    - `fork_tab_links(&self, ws: &Workspace, tab: &Tab, cx: &App) -> TabLinks`. The conversations are those recorded by the tab's terminals whose agent is Claude Code, in pane order.
    - `fork_tabs_with_jira_key(&self, key: &JiraKey, cx: &App) -> Vec<(usize, usize)>`, as (ws_idx, tab_idx) in sidebar order.
    - `fork_dismiss_link(&mut self, conversations: &[String], value: &LinkValue, cx: &mut Context<Self>)`.
    - `fork_persist_links(&self, cx: &mut Context<Self>)`.

**Rules:**
- **`note_conversation(surface, Some(id))`:**
  - if `pending_launch` holds a value for the surface, it is added to `id` as `Launch` and removed from pending;
  - if `last_conversation[surface]` is another id, `carry_over(old, id)`;
  - then `last_conversation[surface] = id`.
- **`note_conversation(surface, None)`** changes nothing. This keeps carry-over across `/clear`'s end-then-start.
- **`seed`** records `last_conversation` without carrying over.
- **`fork_links_seed`:**
  - it seeds each terminal of every workspace that records a Claude conversation;
  - it `retain`s the store to recorded conversation ids plus those in `fork_resume`'s waiting list;
  - it persists if anything was pruned.

  This is the spec's "an entry goes when its tab closes", applied at the next startup, so an undo-reopen within a run keeps its links.

- [ ] **Step 1: Write the failing tests** in `fork_links.rs` (plain `#[test]` on `ForkLinks::load(None)`):
  - `a_held_launch_link_lands_on_the_first_conversation_of_its_surface`;
  - `a_new_conversation_in_the_same_surface_carries_the_links_over`;
  - `an_ended_conversation_in_between_still_carries_over`: `Some(a)`, `None`, then `Some(b)` → `b` has `a`'s Claude links;
  - `seeding_never_carries_over`;
  - `tab_links_merge_conversations_without_duplicates`;
  - `links_file_round_trips`, using `tempfile::tempdir()`, `ForkLinks::load(Some(home))`, `snapshot().unwrap().write()`, then load again.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-app --locked --features gpui_platform/runtime_shaders -E 'test(/fork_links/)'`. Expected: they fail to compile.
- [ ] **Step 3: Implement** `fork_links.rs` and the hooks. Persistence copies `fork_resume::persist_with`: build the snapshot on the main thread, then `cx.background_spawn(smol::unblock(..)).detach()`, and on failure log `paneflow-fork: cannot write links: {error}`.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): keep each Claude conversation's links`

### Task 3: The `fork.link` IPC method

**Files:**
- Create: `src-app/src/app/ipc_handler/fork_link.rs`. It sits inside `ipc_handler`, so it can use `params`, `jsonrpc` and `surface_methods` helpers.
- Modify (hook): `src-app/src/app/ipc_handler/mod.rs`:
  - add `mod fork_link;`;
  - in `handle_ipc`, before the `surface.` prefix arm: `"fork.link" => IpcReply::Ready(self.fork_handle_link(params, cx)),`.
- Modify (hook): `src-app/src/app/ipc_handler/gates.rs`. `capabilities_value`'s `methods` array gains `"fork.link"`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Consumes: Task 1's `JiraKey::parse` and `PrUrl::parse`; Task 2's `fork_links`; `SessionId::parse`; `surface_for_session`; `find_terminal_by_surface_id`; `tab_for_surface`.
- Produces:
  - `fn link_request(params: &serde_json::Value) -> Result<(String, LinkValue), JsonRpcError>`. It returns the session and the value.
  - `impl PaneFlowApp { pub(crate) fn fork_handle_link(&mut self, params: &serde_json::Value, cx: &mut Context<Self>) -> serde_json::Value }`.
  - Wire contract: params `{"scope_session": string, "kind": "jira"|"pr", "value": string}`. The result is `{"linked": <key or canonical url>, "kind": "jira"|"pr", "added": bool, "tab": <tab title>}`.
- **Errors**, all `invalid_params` (exact copy; `<v>` is the value cut to 80 chars):
  - missing or blank session: `'scope_session' must be the calling pane's session id`;
  - bad kind: `'kind' must be "jira" or "pr"`;
  - bad Jira value: `not a Jira issue key or issue URL: <v>`;
  - bad PR value: `not a GitHub pull request URL: <v>`;
  - session not found: `this pane is not open in PaneFlow`;
  - no Claude conversation: `no Claude conversation runs in this pane yet`.
- **On success:** `store.entry(conversation).add(value, LinkSource::Claude)`, then persist, then `cx.notify()`.

- [ ] **Step 1: Write the failing tests** in `fork_link.rs`:
  - `link_request_reports_each_bad_input`: one assertion per error message above, plus the canonicalised success values for `"cxmdev-7"` and `"https://github.com/o/r/pull/3/files"`.
  - `#[gpui::test] a_link_lands_on_the_calling_panes_conversation_only`:
    - build two display-only terminals with different `session_id`s in one workspace, following the harness of `a_moved_tab_takes_its_session_scope_to_the_destination_workspace`;
    - give each a restored Claude `AgentSessionRef` through the same path `restore_agent_session` uses;
    - resolve session A with the pure resolver `fn calling_conversation(workspaces: &[Workspace], session: &str, cx: &App) -> Result<(u64, String), JsonRpcError>`, which returns the surface and the conversation id;
    - assert that it returns A's conversation, never B's.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-app --locked --features gpui_platform/runtime_shaders -E 'test(/fork_link/)'`.
- [ ] **Step 3: Implement** `link_request`, `calling_conversation`, `fork_handle_link` and the hooks.
- [ ] **Step 4: Run the tests and the gate.** Everything passes. Also run `capabilities_never_advertise_the_retired_ai_methods`, which still passes.
- [ ] **Step 5: Commit.** `feat(fork): accept links from the calling pane over IPC`

### Task 4: Claude's two MCP tools and the `paneflow-links` skill

**Files:**
- Modify (hook): `crates/paneflow-mcp/src/tools.rs`:
  - specs, args and dispatch arms for `link_jira_issue` and `link_pull_request`;
  - a `link_annotations` object;
  - test fixes.
- Modify (hook): `crates/paneflow-mcp/src/bridge.rs`, adding `pub fn fork_link(&self, kind: &'static str, value: &str) -> Result<Value, BridgeError>`.
- Modify (hook): `crates/paneflow-mcp/src/mcp.rs`, adding one sentence to the server instructions.
- Create: `mcps/paneflow/tools/link_jira_issue.json`, `mcps/paneflow/tools/link_pull_request.json`
- Create: `skills/paneflow-links/SKILL.md`
- Modify (hook): `crates/paneflow-mcp-install/src/integrations.rs`. Generalise the conductor skill install and removal to a list of embedded skills: `[(CONDUCTOR_SKILL, CONDUCTOR_SKILL_SOURCE), (LINKS_SKILL, LINKS_SKILL_SOURCE)]`, with `LINKS_SKILL = "paneflow-links"` and `include_str!("../../../skills/paneflow-links/SKILL.md")`. Versioning, the sha256 record and keep-if-modified work as for the conductor skill.
- Modify: `FORK.md` (hook rows, plus a "Claude permissions" note: allow `mcp__paneflow__link_jira_issue` and `mcp__paneflow__link_pull_request`)

**Interfaces:**
- Consumes: Task 3's wire contract.
- **Bridge:**
  - `fork_link` requires `self.source`, the calling session. Without it: `BridgeError::Scope("link tools need PANEFLOW_SESSION_ID: run Claude inside a PaneFlow pane")`.
  - It calls `self.call("fork.link", {"scope_session": source, "kind": kind, "value": value})`.
- **Tool specs** (exact copy; `annotations` is `{"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}`):
  - `link_jira_issue`:
    - description: `Tell PaneFlow which Jira issue the work in your pane is about, so its tab shows the issue. Call it when the user hands you an issue (a key such as PROJ-123, or its URL) and when you start working on one. Don't call it for an issue that is only mentioned in passing.`
    - input `{"key": {"type": "string", "minLength": 1, "maxLength": 200, "description": "Jira issue key (PROJ-123) or its browse URL."}}`, required `["key"]`, `additionalProperties: false`.
  - `link_pull_request`:
    - description: `Tell PaneFlow which GitHub pull request the work in your pane belongs to, so its tab shows it. Call it right after gh pr create prints the PR URL, and when you are asked to work on, review or fix an existing pull request. Don't call it for a PR that is only mentioned in passing.`
    - input `{"url": {"type": "string", "minLength": 1, "maxLength": 300, "description": "Pull request URL, e.g. https://github.com/owner/repo/pull/123."}}`, required `["url"]`.
- **Tool result text:**
  - added: `Linked <linked> to this PaneFlow tab.`;
  - not added: `<linked> is already linked to this PaneFlow tab.`;
  - errors: the bridge error string, with `isError: true`.
- **Server instructions sentence** (exact): `link_jira_issue and link_pull_request tell PaneFlow which Jira issue or pull request your pane works on; they only change your own pane's tab.`
- **SKILL.md:**
  - Frontmatter `name: paneflow-links`. `description: Use when working inside a PaneFlow pane and the user hands you a Jira issue, you start working on a Jira issue, you open a pull request with gh pr create, or you are asked to work on, review or fix an existing pull request.`
  - The body gives the three call moments from spec §4, says not to call either tool for passing mentions, and says to retry neither tool when it answers that no Claude conversation runs yet.

- [ ] **Step 1: Write the failing tests:**
  - In tools.rs, with the existing `FakeTransport`:
    - `link_jira_issue_sends_the_calling_session_and_the_key`;
    - `link_pull_request_sends_the_url`;
    - `a_link_without_a_calling_session_is_a_scope_error`;
    - `a_refused_link_is_a_tool_error_carrying_the_app_message`, using `.with_err("fork.link", "not a GitHub pull request URL: x")`.
  - In integrations.rs: `the_links_skill_is_installed_next_to_the_conductor_skill`. Assert the frontmatter `name: paneflow-links`, the version line, and that removal deletes both unmodified skills.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-mcp -p paneflow-mcp-install --locked`.
- [ ] **Step 3: Implement** the tools, the bridge, the manifests, the skill and the install generalisation. Fix the existing tests that index tools: `an_oversized_tool_description_fails_the_budget_and_names_its_size` uses `tools[4]`; give it the new count. `read_tools_announce_read_only_and_the_write_tool_announces_a_destructive_write` gains an arm for the two link tools that asserts `link_annotations`. `static_manifests_match_runtime_specs` and `the_tools_list_fits_its_context_budget` must pass unchanged.
- [ ] **Step 4: Run the tests, the gate and `bash scripts/check-helper-sizes.sh`.** Everything passes, and `paneflow-mcp` stays under 524,288 B.
- [ ] **Step 5: Commit.** `feat(fork): let Claude link Jira issues and pull requests to its tab`

### Task 5: Jira settings, the token and the client

**Files:**
- Create: `crates/paneflow-fork/src/jira.rs` (pure)
- Create: `src-app/src/app/fork_jira.rs` (state, credentials, HTTP)
- Create: `src-app/src/settings/tabs/fork_jira.rs` (the Settings section)
- Modify (hook): `src-app/src/app/mod.rs` (`pub(crate) mod fork_jira;`); `src-app/src/settings/tabs/mod.rs` (module)
- Modify (hook): `src-app/src/main.rs`, adding the field `fork_jira: crate::app::fork_jira::ForkJira`.
- Modify (hook): `src-app/src/app/bootstrap.rs`. Init with `ForkJira::load(home, cx)`, which reads `jira.json` and `jira-cache.json`, creates the `TextInput` entities, and starts the credentials read.
- Modify (hook): `src-app/src/app/window.rs`, adding `SettingsSection::ForkJira`.
- Modify (hook): `src-app/src/settings/chrome.rs`:
  - a `NavItem { section: ForkJira, label: "Jira", .. }` in the "Integrations" group, using an existing icon;
  - `section_title`;
  - the body dispatch to `render_fork_jira_content`.
- Modify (hook): `src-app/src/settings/search.rs`: the `section_copies` and `section_headers` arms, plus `every_section_matches_the_empty_query`'s list.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- **Produces in `paneflow_fork::jira`:**
  - Constants: `DEFAULT_JQL`, `DEFAULT_FIRST_MESSAGE` (spec values), `TOKEN_ENV: &str = "PANEFLOW_JIRA_API_TOKEN"`.
  - `struct JiraSettings { pub site: String, pub email: String, pub jql: String, pub first_message: String }`. Serde with defaults. `JiraSettings::is_connected_shape(&self) -> bool`.
  - `fn normalize_site(raw: &str) -> Option<String>`. It trims, requires `https`, and keeps only `https://<host>`: no path, no trailing slash, host lowercased.
  - `fn normalize_email(raw: &str) -> Option<String>`. It trims and requires exactly one `@` with text on both sides.
  - `fn first_message(template: &str, key: &JiraKey, summary: &str) -> String`. It replaces `{key}` and `{summary}`, with the summary cut to its first line and 200 chars.
  - `enum StatusCategory { ToDo, InProgress, Done, Unknown }`, from Jira's `statusCategory.key` (`new`, `indeterminate`, `done`).
  - `struct JiraIssue { pub key: JiraKey, pub summary: String, pub status: String, pub category: StatusCategory, pub priority: Option<String> }`, with serde.
  - `fn parse_search(body: &serde_json::Value) -> Vec<JiraIssue>`, reading `issues[].{key, fields.summary, fields.status.name, fields.status.statusCategory.key, fields.priority.name}`.
  - `fn parse_issue(body: &serde_json::Value) -> Option<JiraIssue>`.
  - `fn browse_url(site: &str, key: &JiraKey) -> String`.
  - `fn basic_auth(email: &str, token: &str) -> String`, which gives `"Basic " + paneflow_host::protocol::encode_data(email:token)`.
  - `struct CachedDetail { pub at: u64, pub issue: Option<JiraIssue> }`. The time is in unix seconds; a `None` issue means "Jira says it doesn't exist".
  - `struct JiraCache { pub fetched_at: Option<u64>, pub issues: Vec<JiraIssue>, pub details: BTreeMap<String, CachedDetail> }`, with `encode`/`decode`.
  - Path functions: `jira_settings_path_in(home)` → `home/fork/jira.json`; `jira_cache_path_in(home)` → `home/fork/jira-cache.json`.
- **Produces in `src-app` `fork_jira.rs`:**
  - `pub(crate) struct Secret(String)` with a redacted `Debug`.
  - `pub(crate) struct JiraConn { pub site: String, pub email: String, token: Secret }`.
  - `pub(crate) enum JiraError { Unauthorized, Status(u16), Network(String), Parse }`. `Display` (exact copy):
    - `Unauthorized`: `Jira refused the API token. Replace it in Settings > Jira.`
    - `Status(code)`: `Jira answered HTTP {code}.`
    - `Network(kind)`: `Couldn't reach Jira: {kind}.`
    - `Parse`: `Jira sent an answer PaneFlow couldn't read.`
  - `pub(crate) fn jira_search(base: &str, conn: &JiraConn, jql: &str) -> Result<Vec<JiraIssue>, JiraError>`. It sends `GET {base}/rest/api/3/search/jql` with query `jql`, `fields=summary,status,priority` and `maxResults=50`.
  - `pub(crate) fn jira_issue(base: &str, conn: &JiraConn, key: &JiraKey) -> Result<Option<JiraIssue>, JiraError>`. It sends `GET {base}/rest/api/3/issue/{key}?fields=summary,status,priority`, and a 404 gives `Ok(None)`.
  - Both send headers `Authorization: basic_auth(..)`, `Accept: application/json` and `User-Agent: paneflow-fork/<CARGO_PKG_VERSION>`, with `timeout_global(15 s)`.
  - `pub(crate) struct ForkJira`, holding:
    - the settings and paths;
    - `conn: Option<JiraConn>`;
    - `token_source: TokenSource { None, Keychain, Env }`;
    - the cache;
    - `last_error: Option<String>`;
    - the settings `TextInput`s;
    - a `settings_notice: Option<String>`.
  - `impl PaneFlowApp`:
    - `fork_jira_connected(&self) -> bool`
    - `fork_jira_browse_url(&self, key: &JiraKey) -> Option<String>`
    - `fork_jira_save_settings(&mut self, cx)`
    - `fork_jira_save_token(&mut self, cx)`
    - `fork_jira_remove_token(&mut self, cx)`
    - `fork_jira_test_connection(&mut self, cx)`
- **Credentials:**
  - `cx.read_credentials(&site)` returns `(account, bytes)`; the token is the UTF-8 bytes, trimmed.
  - Save calls `cx.write_credentials(&site, &email, token.as_bytes())`, then clears the input.
  - Remove calls `cx.delete_credentials(&site)`.
  - A non-empty `PANEFLOW_JIRA_API_TOKEN` overrides the stored token, and the section then says `Using PANEFLOW_JIRA_API_TOKEN from the environment.`
- **The Settings section** (title `Jira`) has these rows, using the agent-profile editor's `editor_row` + `input_box` pattern:
  - `Site`, placeholder `https://your-site.atlassian.net`;
  - `Email`;
  - `API token`:
    - an input with `Save`;
    - once stored, the input is replaced by `Saved in the system keychain` with `Replace` and `Remove`;
    - hint: `Create one at id.atlassian.com > Security > API tokens.`
  - `Issue filter (JQL)`;
  - `First message`, hint `{key} and {summary} are filled in.`;
  - buttons `Save` and `Test connection`. A test answers `Connected: {n} issues match.` or the `JiraError` text.

  An invalid site or email shows `Enter an https:// Jira site.` or `Enter the email of your Atlassian account.` and saves nothing.

- [ ] **Step 1: Write the failing tests:**
  - In `jira.rs`:
    - `sites_normalize_to_scheme_and_host`:
      - `"https://ipsos-cx.atlassian.net/jira/your-work"` → `"https://ipsos-cx.atlassian.net"`;
      - a trailing `/` is removed;
      - `"http://x.atlassian.net"` → `None`;
      - `" https://X.atlassian.net "` → lowercased host.
    - `emails_need_one_at_sign`.
    - `the_first_message_fills_key_and_a_one_line_summary`.
    - `search_and_issue_bodies_parse`, using fixed JSON samples with and without `priority`.
    - `the_cache_round_trips`.
    - `basic_auth_encodes_email_and_token`: `basic_auth("a@b.c", "t") == "Basic YUBiLmM6dA=="`.
  - In `fork_jira.rs`, with a loopback server copied from `update/verified_download_tests.rs`:
    - `the_search_sends_basic_auth_and_the_jql`: assert the request line, the query and the `Authorization` header;
    - `a_401_is_unauthorized_and_never_echoes_the_token`: the `Display` and `Debug` of the error and of `JiraConn` don't contain the token;
    - `a_missing_issue_is_none`.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-fork -p paneflow-app --locked --features gpui_platform/runtime_shaders -E 'test(/jira/)'`.
- [ ] **Step 3: Implement** the pure module, the client, the state, the credentials flow and the Settings section with its hooks.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): connect to Jira with a token from the system keychain`

### Task 6: Chips and their dropdown on the tab row

**Files:**
- Create: `src-app/src/app/sidebar/fork_chips.rs`
- Modify (hook): `src-app/src/app/sidebar/mod.rs`, adding `mod fork_chips;`.
- Modify (hook): `src-app/src/app/sidebar/tab_row.rs`. Replace `.children(diffstat.map(|chip| div().flex_none().ml_auto().child(chip)))` at the end of `title_main` with `.children(fork_chips::trailing(diffstat, chips))`, where `chips = self.fork_render_tab_chips(ws, tab, content_width, ui, cx)`.
- Modify: `src-app/src/app/fork_links.rs`. `ForkLinks` gains `pub(crate) chip_menu: Option<ChipMenu>`, where `fork_chips` defines `pub(crate) struct ChipMenu { pub tab_id: u64, pub kind: ChipKind }`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Consumes: Task 2's `fork_tab_links`, `fork_dismiss_link`, `chip_menu`; Task 5's `fork_jira_browse_url`; `open_external_url`; `ActionMenu`/`MenuItem`/`MenuHandlers`/`menu_reveal`; `squircle_skin`; the `lane.rs` badge constants; `PrState::color`/`rank`.
- **Produces:**
  - `pub(crate) enum ChipKind { Jira, Pr }`.
  - `pub(super) struct JiraChipItem { pub key: JiraKey, pub summary: Option<SharedString>, pub status: Option<SharedString> }`.
  - `pub(super) struct PrChipItem { pub url: PrUrl, pub title: Option<SharedString>, pub state: Option<PrState> }`.
  - `pub(super) struct TabChips { pub conversations: Vec<String>, pub jira: Vec<JiraChipItem>, pub prs: Vec<PrChipItem> }`.
  - `impl PaneFlowApp { pub(super) fn fork_chip_items(&self, ws: &Workspace, tab: &Tab, cx: &App) -> TabChips }`. Here summary, title and state are `None`; Tasks 7 and 8 fill them.
  - `pub(super) fn chip_label(kind: ChipKind, count: usize, first: &str, compact: bool) -> String`.
  - `pub(super) fn pr_chip_state(items: &[PrChipItem]) -> Option<PrState>`.
  - `pub(super) fn chip_tooltip(chips: &TabChips, kind: ChipKind) -> String`.
  - `pub(super) fn trailing(diffstat: Option<AnyElement>, chips: Vec<AnyElement>) -> Option<AnyElement>`. It gives one `flex_none().ml_auto().flex().gap(4)` row, or `None` when both are empty.
  - `pub(super) const CHIP_COMPACT_BELOW_ROW_WIDTH: f32 = 320.0`.
- **Copy and looks** (spec §5):
  - Labels:
    - one Jira chip: the key;
    - several: `{first} +{n-1}`;
    - one PR: `#{number}`;
    - several: `{n} PRs` followed by `▾`;
    - compact: `{n}`.
  - Jira glyph: an 8 px square rotated 45°, `#4c9aff` in dark and `#0052cc` in light.
  - PR glyph: `icons/git-pull-request.svg` at 11 px, in `PrState::color` of `pr_chip_state`, or `ui.muted` when unknown.
  - Pill: `STATUS_BADGE_HEIGHT` 18, `STATUS_BADGE_PADDING_X` 6, `STATUS_BADGE_RADIUS` 6, fill `ui.text.opacity(STATUS_BADGE_TINT_DARK | _LIGHT)`, text `ui.text` at 12 px `MEDIUM`.
  - Tooltip:
    - one item: `{summary or title} · {status or state}`, or the bare value;
    - several Jira issues: `{n} Jira issues`;
    - several PRs: the count by state, e.g. `2 open · 1 merged`.
  - Debug selectors: `fork-chip-jira-{tab_id}`, `fork-chip-pr-{tab_id}`.
- **Click:**
  - `on_mouse_down(Left)` calls `cx.stop_propagation()`, so the row doesn't drag or select.
  - **One link:**
    - a PR opens with `open_external_url(url)`;
    - a Jira key opens `fork_jira_browse_url`. With no site it shows the toast `Set your Jira site in Settings > Jira to open {key}.`
  - **Several:** the click toggles `chip_menu`.
- **Menu:**
  - It is anchored with `deferred(menu_reveal(.., div().absolute().top(px(22.)).right(px(0.)).occlude().child(menu.element(..)))).with_priority(3)`.
  - Each item is glyph + `#{n} {title}` or `{key} {summary}`, with detail `{repo} · {State}` or `{status}`. Activating an item opens it.
  - A trailing ✕ is built with `MenuItem::trailing(px(16.), Rc::new(..))`. It has its own `on_mouse_down` stop and an `on_click` that updates the app through a `WeakEntity<PaneFlowApp>`, calling `fork_dismiss_link`. Its tooltip is `Remove this link from the tab`.
  - Dismissing the menu clears `chip_menu`.

- [ ] **Step 1: Write the failing tests** in `fork_chips.rs`:
  - `chip_labels_follow_the_count_and_width`: the full and compact forms above;
  - `the_pr_chip_takes_the_most_important_state`: open > draft > merged > closed;
  - `tooltips_count_by_state`;
  - `#[gpui::test] a_long_title_truncates_before_the_chips_do`. Draw `sidebar_title_row(240., title, ..)` with `trailing(None, chips)` as in `title_and_branch_widths`, then assert that the chips keep their measured width and the title shrinks.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-app --locked --features gpui_platform/runtime_shaders -E 'test(/fork_chips/)'`.
- [ ] **Step 3: Implement** the chips, the menu and the hook.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(sidebar): show a tab's Jira issues and pull requests as chips`

### Task 7: Jira details for linked keys

**Files:**
- Modify: `src-app/src/app/fork_jira.rs`
- Modify: `src-app/src/app/sidebar/fork_chips.rs`. `fork_chip_items` fills `summary` and `status`.
- Modify (hook): `src-app/src/app/workspace_ops/git_watch.rs`. Next to the 30 s tick's `refresh_pull_requests`: `self.fork_refresh_links(cx);`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Consumes: Task 5's `jira_issue`, `JiraCache.details`; Task 2's `fork_tab_links`.
- Produces on `impl PaneFlowApp`:
  - `fork_jira_detail(&self, key: &JiraKey) -> Option<&JiraIssue>`.
  - `fork_jira_confirmed(&mut self, key: &JiraKey, cx: &mut Context<Self>) -> Option<bool>`. It returns `Some(true)` or `Some(false)` from a fresh cache entry. Otherwise it schedules one fetch and returns `None`. Without a connection it returns `Some(false)`.
  - `fork_refresh_links(&mut self, cx: &mut Context<Self>)`. It refetches details older than 5 min for every key that a tab shows. Tasks 8 and 9 extend it.
- **Rules:**
  - Fetches run through `smol::unblock`, one at a time per key: there is an in-flight set.
  - An `Unauthorized` or a network failure sets `last_error` and `ForkJira.paused_until = now + 300 s`. Until then no Jira request of any kind is made: no details, no rail refresh, no test-connection retry by the tick. A forced refresh, or saving new settings or a new token, clears the pause.
  - Results are stored with their time, and the cache is persisted.
  - When a detail arrives, every conversation waiting on that key (`ForkLinks.awaiting_key: HashMap<String, Vec<(String, u64)>>`, filled by Task 8) is followed again.

- [ ] **Step 1: Write the failing tests:**
  - `a_fresh_detail_answers_without_a_fetch`;
  - `a_stale_or_missing_detail_schedules_one_fetch`;
  - `without_a_connection_nothing_is_fetched_and_keys_are_unconfirmed`.

  Also `a_refused_token_pauses_every_jira_request_for_five_minutes`.

  Test the pure cache policy `fn detail_needs_fetch(cache: &JiraCache, key: &str, now: u64, inflight: &HashSet<String>, paused_until: Option<u64>) -> bool` and `fn confirmed(cache: &JiraCache, key: &str, now: u64) -> Option<bool>`.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** the policy, the fetch and the hook.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): show the Jira summary and status of linked issues`

### Task 8: Follow Claude's folder, and read the branch's issue and PRs

**Files:**
- Create: `crates/paneflow-fork/src/transcript.rs`
- Create: `src-app/src/app/fork_branch_links.rs`
- Modify: `src-app/src/app/ipc_handler/fork_link.rs`, adding `fork_agent_frame`.
- Modify (hook): `src-app/src/app/ipc_handler/agent_frames.rs`. In `apply_projected_agent_metadata`, right after `self.apply_conversation_signal(..)`: `self.fork_agent_frame(method, params, surface_id, cx);`.
- Modify (hook): `src-app/src/app/mod.rs`, adding `pub(crate) mod fork_branch_links;`.
- Modify: `src-app/src/app/fork_links.rs`. When a conversation is first noted and has no folder, its folder becomes the `AgentSessionRef.cwd`.
- Modify: `src-app/src/app/sidebar/fork_chips.rs`. `fork_chip_items` fills PR `title` and `state`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- **Produces in `paneflow_fork::transcript`:**
  - `pub const TRANSCRIPT_TAIL_BYTES: u64 = 256 * 1024`.
  - `pub fn read_tail(path: &Path, bytes: u64) -> std::io::Result<String>`. It accepts regular files only, seeks to `len - bytes`, and decodes lossily.
  - `pub fn latest_cwd(tail: &str) -> Option<String>`. It walks the lines from the end, drops a partial first line when the tail was cut, skips entries with `"isSidechain": true`, and returns the first non-empty string `cwd`.
- **Produces in `fork_branch_links.rs`:**
  - `pub(crate) enum FolderBranch { Skip, Branch { checkout: PathBuf, branch: String } }`.
  - `pub(crate) fn folder_branch(folder: &Path, shared_checkout: &Path) -> FolderBranch`:
    - It uses `GitLocation::probe` and compares the canonical `worktree_root` to the canonical `shared_checkout`; equal means `Skip`.
    - It reads the branch with `git_stdout(folder, &["symbolic-ref", "--quiet", "--short", "HEAD"], 5 s, 4096)`. Detached means `Skip`.
    - It gets the default branch from `git_stdout(.., &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])` minus the `origin/` prefix, or `main` and `master` when that is absent. The default branch means `Skip`.
    - Not a repo means `Skip`.
  - `pub(crate) struct PrInfo { pub url: PrUrl, pub title: String, pub state: PrState }`.
  - `pub(crate) fn parse_pr_rows(body: &serde_json::Value) -> Vec<PrInfo>`. It reads the `number,title,state,isDraft,url` rows and maps `OPEN` plus draft to `Draft`, as `pull_request::pick` does.
  - `fn branch_pull_requests(checkout: &Path, branch: &str, space_env: &[(String, String)]) -> Result<Vec<PrInfo>, ()>`. It runs `gh pr list --head <branch> --state all --json number,title,state,isDraft,url --limit 20` in `checkout`, with `GH_PAGER=""`, `NO_COLOR=1`, the space env, a 15 s deadline and a 256 KiB cap.
  - `fn pull_request_info(url: &PrUrl, space_env: &[(String, String)]) -> Result<Option<PrInfo>, ()>`. It runs `gh pr view <url> --json number,title,state,isDraft,url`.
  - `pub(crate) struct ForkPrInfo`, a cache by canonical url with time, in-flight set and `backoff_until`. TTL is 300 s, backoff 600 s. It is a field of `ForkLinks`.
  - `impl PaneFlowApp`:
    - `fork_follow_folder(&mut self, conversation: &str, surface: u64, cx)`, which probes, lists and calls `set_branch`;
    - `fork_pr_info(&self, url: &PrUrl) -> Option<&PrInfo>`;
    - an extension of `fork_refresh_links` that refetches PR info older than 5 min for every PR a tab shows, and re-probes live conversations whose branch links are older than 5 min.
- **`fork_agent_frame`** acts on the Stop method (the `METHOD_STOP` constant `apply_projected_agent_metadata` matches):
  - it reads `read_transcript_path(params)` and the surface's Claude conversation;
  - it runs `read_tail` + `latest_cwd` off-thread;
  - it stores the folder with `set_folder`, then calls `fork_follow_folder`.
- **`fork_follow_folder`:**
  - the shared checkout is the surface's workspace `worktree_root`;
  - `Skip` gives `set_branch(vec![])`;
  - `Branch` gives `set_branch(prs ++ [Jira(key)])`, where the key comes from `jira_key_in_branch(branch)` and only counts if `fork_jira_confirmed(key) == Some(true)`;
  - a `None` from that check records `(conversation, surface)` in `ForkLinks.awaiting_key[key]`, so Task 7's detail arrival re-runs the follow;
  - a `gh` failure starts the backoff and keeps the previous PR links;
  - persist and notify on change.

- [ ] **Step 1: Write the failing tests:**
  - In `transcript.rs`:
    - `latest_cwd_takes_the_last_main_chain_entry`;
    - `a_cut_first_line_is_ignored`;
    - `latest_cwd_is_found_in_the_tail_of_a_large_transcript`: write a 12 MiB file of filler lines followed by one line with `"cwd":"/w/feature"` into a tempdir, and assert `read_tail` + `latest_cwd` gives `/w/feature`.
  - In `fork_branch_links.rs`, using `crate::git_fixture` (`committed_repo`, `run`):
    - `a_claude_worktree_inside_the_project_folder_is_not_the_shared_checkout`: run `git worktree add .claude/worktrees/x -b feature/CXMDEV-7-x` inside the repo, then expect `Branch { branch: "feature/CXMDEV-7-x", .. }`;
    - `the_shared_checkout_and_the_default_branch_are_skipped`;
    - `a_detached_head_is_skipped`;
    - `pr_rows_parse_with_draft_as_its_own_state`.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-fork -p paneflow-app --locked --features gpui_platform/runtime_shaders -E 'test(/transcript|fork_branch_links/)'`.
- [ ] **Step 3: Implement** the modules, the frame hook and the refresh extension.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): link the issue and pull requests of the branch Claude works on`

### Task 9: The Jira issues rail

**Files:**
- Create: `src-app/src/app/fork_jira_rail.rs`
- Modify: `src-app/src/app/fork_jira.rs`. It gains the rail state, the `ui.json` load and save, and the issue refresh.
- Modify (hook): `src-app/src/app/actions.rs`, adding `ToggleForkJiraRail` to `actions!`.
- Modify (hook): `src-app/src/keybindings/registry.rs`, adding `ActionMeta { name: "toggle_fork_jira_rail", factory: || Box::new(crate::ToggleForkJiraRail), context: "", description: "Toggle Jira issues rail", group: ShortcutGroup::Agents }`.
- Modify (hook): `src-app/src/keybindings/defaults.rs`, adding `DefaultBinding { key: "secondary-alt-j", action_name: "toggle_fork_jira_rail", context: None }`.
- Modify (hook): `src-app/src/app/command_palette/catalog.rs`, adding `Command { label: "Toggle Jira issues", icon: Some("icons/palette/list-tree.svg"), keywords: "jira issues tickets", .., kind: Kind::Action("toggle_fork_jira_rail") }`. Take `needs` and `section` from the Files sidebar entry.
- Modify (hook): `src-app/src/app/render.rs`:
  - `.on_action(cx.listener(Self::handle_toggle_fork_jira_rail))`;
  - at the right-rail block (205-216): `let fork_rail_width = self.rendered_fork_jira_rail_width(window);` and `right_rail_width` becomes the max of the two rail widths;
  - `self.render_fork_jira_rail(cx)` is mounted next to the sessions rail mount (816-830) while its width is above 0, with the same `pt(title_bar_h)`, `overflow_hidden` and opacity treatment.
- Modify (hook): `src-app/src/window_chrome/title_bar.rs`:
  - field `pub fork_jira_open: Option<bool>`;
  - a toggle built like `toggle-diff-dock`, with id `toggle-fork-jira`, icon `icons/list-details.svg` and tooltip `Jira issues`;
  - `TitleBarEvent::ToggleForkJira`.
- Modify (hook): render.rs pushes `tb.fork_jira_open = Some(self.fork_jira.rail_open)`. `event_handlers/mod.rs` `handle_title_bar_event` gains `ToggleForkJira => self.fork_toggle_jira_rail(cx)`.
- Modify (hook): `src-app/src/app/sessions_sidebar.rs`. `open_sessions_sidebar_for_pane` calls `self.fork_close_jira_rail(cx)` before it opens.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Consumes: Task 5's `ForkJira`, `jira_search`, `last_error`; Task 2's `fork_tabs_with_jira_key`; `close_sessions_sidebar`; `SidebarWidthAnimation`; `DragPreview`; `TextInput`.
- **Produces:**
  - `pub(crate) const FORK_JIRA_RAIL_WIDTH: f32 = 300.0`.
  - `pub(crate) fn filter_issues<'a>(issues: &'a [JiraIssue], query: &str) -> Vec<&'a JiraIssue>`. It matches case-insensitive substrings on the key or summary, and an empty query matches all.
  - `pub(crate) fn rail_needs_refresh(last_attempt: Option<u64>, now: u64, paused_until: Option<u64>, force: bool) -> bool`:
    - true when forced;
    - otherwise false while `now < paused_until`;
    - otherwise true when there was never an attempt or the last attempt (success or failure) is older than 300 s.
  - `pub(crate) struct ForkJiraIssueDrag { pub key: JiraKey, pub summary: SharedString }`.
  - `impl PaneFlowApp`:
    - `handle_toggle_fork_jira_rail(&mut self, _: &ToggleForkJiraRail, window, cx)`
    - `fork_toggle_jira_rail(&mut self, cx)`
    - `fork_set_jira_rail_open(&mut self, open: bool, cx)`. It closes the sessions rail when opening, animates 280 ms like the sessions rail, saves `ui.json`, and refreshes when stale.
    - `fork_close_jira_rail(&mut self, cx)`
    - `rendered_fork_jira_rail_width(&mut self, window) -> f32`
    - `render_fork_jira_rail(&self, cx) -> AnyElement`
    - `fork_refresh_jira_issues(&mut self, force: bool, cx)`
- `ui.json` is `{"jira_rail_open": bool}`. It is loaded at bootstrap with `ForkJira` and written off-thread.
- **Rail copy** (exact):
  - header `My Jira issues · {n}`, with a refresh button (`icons/refresh.svg`, tooltip `Refresh`) and a close button (tooltip `Close`);
  - filter placeholder `Filter issues`;
  - not set up: `Connect Jira to see your issues.` with button `Open Jira settings`, which calls `open_settings_at(SettingsSection::ForkJira, ..)`;
  - empty: `No unfinished issues assigned to you.`;
  - after a failed refresh, under the header, muted: `Couldn't refresh: {error}`.
- **Rows** follow mockup B:
  - line 1: the key (12 px semibold muted), the priority name (11 px muted) when present, `● in a tab` (11 px, `#83c3ff`) when `fork_tabs_with_jira_key` is non-empty, and the status lozenge on the right. Its colour comes from the category: ToDo is `ui.text` at 0.10 on muted text, InProgress is `#4c9aff` at 0.20 on `#85b8ff`, Done is the PR-open green at 0.16;
  - line 2: the summary, 13 px medium, one line with ellipsis;
  - hover uses the sidebar hover tint;
  - each row is `.on_drag(ForkJiraIssueDrag{..}, |d, _, _, cx| cx.new(|_| DragPreview { title: "{key} {summary}", icon: "icons/list-details.svg" }))`.

  Task 10 adds the click.
- **Refresh:**
  - on open when stale;
  - from `fork_refresh_links` on the 30 s tick while the rail is open and stale;
  - on the refresh button (forced).

  Without a connection nothing is fetched. An `Unauthorized` or a network failure keeps the list, sets `last_error`, and starts Task 7's 5-minute pause. Every attempt records `last_attempt`, held in memory. Results go to `JiraCache` and are persisted.

- [ ] **Step 1: Write the failing tests:**
  - `the_filter_matches_key_or_summary_in_any_case`;
  - `the_rail_refreshes_when_forced_unfetched_or_older_than_five_minutes`;
  - `an_unauthorized_refresh_waits_for_the_next_tick`: after a failed attempt at `t` with `paused_until = t + 300`, the policy says false at `t + 30` and `t + 299`, and true at `t + 300`; forced is always true;
  - `ui_state_round_trips`;
  - `every_command_action_exists_in_the_registry` and `registry_has_unique_action_names` still pass.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** the rail, the toggles, the one-rail rule and the hooks.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): add the Jira issues rail`

### Task 10: Start a Claude tab from an issue

**Files:**
- Modify: `src-app/src/app/fork_claude_tab.rs`
- Modify: `src-app/src/app/fork_jira_rail.rs`, adding the row click and the start logic.
- Modify (hook): `src-app/src/terminal/shell.rs`. `resolve_default_shell` becomes `pub(crate)`.
- Modify (hook): `src-app/src/app/sidebar/workspace_row.rs`. The `ws-drop-{ws_id}` element gains `.drag_over::<ForkJiraIssueDrag>(..)`, in the sidebar's existing drop blue, and `.on_drop(cx.listener(move |this, drag: &ForkJiraIssueDrag, window, cx| this.fork_start_issue(&drag.key, IssueTarget::Workspace(ws_id), window, cx)))`.
- Modify: `FORK.md` (hook rows)

**Interfaces:**
- Consumes: Task 5's `first_message`, settings `first_message` and `JiraIssue`; Task 2's `hold_launch` and `fork_tabs_with_jira_key`; Task 9's rail and drag payload; `claude_preset_index`; `pane_palette_presets`; `Preset::{command, env, profile, opens_a_team, ensure_launchable}`; `open_tab_with_surface`; `Tab::set_title(.., TabTitleSource::User)`; `ShellQuoting::for_shell`; `select_workspace_tab`; `shown_workspace_idx`.
- **Produces in `fork_claude_tab.rs`:**
  - `pub(crate) const FIRST_MESSAGE_ENV: &str = "PANEFLOW_FORK_FIRST_MESSAGE"`.
  - `pub(crate) fn first_message_argument(quoting: ShellQuoting) -> Option<&'static str>`:
    - `Posix` gives `"$PANEFLOW_FORK_FIRST_MESSAGE"`, including the double quotes;
    - `PowerShell` gives `$env:PANEFLOW_FORK_FIRST_MESSAGE`;
    - `Cmd` and `Wsl` give `None`.
  - `pub(crate) fn with_first_message(command: String, mut env: HashMap<String, String>, message: &str, quoting: ShellQuoting) -> (String, HashMap<String, String>)`:
    - With an argument, it appends `" " + argument` to the command and inserts `FIRST_MESSAGE_ENV = message`.
    - Without one, it returns both unchanged.
  - `pub(crate) struct ClaudeStart { pub message: String, pub title: String, pub link: LinkValue }`.
  - `impl PaneFlowApp { pub(crate) fn open_claude_tab_with(&mut self, ws_idx: usize, start: ClaudeStart, window: &mut Window, cx: &mut Context<Self>) -> bool }`. It reuses the `+` preset:
    - no Claude preset: it falls back to `open_claude_tab`, which shows the picker with `CLAUDE_HIDDEN`;
    - `ensure_launchable` fails: `show_toast(message)`;
    - it adds `TEAM_ENV` when `opens_a_team()`;
    - the shell is `ShellQuoting::for_shell(&resolve_default_shell(cached_config.default_shell))`;
    - then `open_tab_with_surface(ws_idx, start.title.clone(), preset.profile(), SurfaceLaunch { command, env }, ..)`;
    - on success:
      - `active_tab_mut().set_title(&start.title, TabTitleSource::User)`;
      - `fork_links.hold_launch(new surface id, start.link)`, where the surface id is the new tab's first terminal entity id;
      - `save_session`.
- **Produces in `fork_jira_rail.rs`:**
  - `pub(crate) enum IssueTarget { Selected, Workspace(u64) }`.
  - `pub(crate) fn issue_title(key: &JiraKey, summary: &str) -> String`, giving `"{key} {summary}"` with the summary cut to its first line.
  - `impl PaneFlowApp { pub(crate) fn fork_start_issue(&mut self, key: &JiraKey, target: IssueTarget, window, cx) }`:
    - `Selected` with an existing tab: switch to the first `(ws, tab)` from `fork_tabs_with_jira_key`, showing that workspace first if it isn't the one on screen, then `select_workspace_tab`. Nothing is started.
    - `Selected` with no tab: open a new tab in `shown_workspace_idx()`.
    - `Workspace(id)`: always open a new tab in that workspace, resolving its index from the id at drop time.
    - The summary comes from the rail's issue or `fork_jira_detail`. The message is `first_message(settings.first_message, key, summary)`.
    - No workspace on screen: the toast `Open a project first.`

  The rail row's click calls `fork_start_issue(key, IssueTarget::Selected, ..)`.

- [ ] **Step 1: Write the failing tests** in `fork_claude_tab.rs` and `fork_jira_rail.rs`:
  - `the_typed_command_never_contains_the_message`. Call `with_first_message("clear && claude".into(), env, "Fix \"x\"; rm -rf ~ $(whoami) `id`\nmore", ShellQuoting::Posix)` and assert:
    - the command is exactly `clear && claude "$PANEFLOW_FORK_FIRST_MESSAGE"`;
    - the env holds the message unchanged;
    - the command has no `rm`, `$(`, backtick or newline.
  - `powershell_reads_the_message_from_its_env_drive`.
  - `cmd_gets_no_first_message`: the command and env come back unchanged.
  - `issue_titles_use_the_key_and_the_first_summary_line`.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** the launch, the start logic, the click and the drop hook.
- [ ] **Step 4: Run the tests and the gate.** Everything passes.
- [ ] **Step 5: Commit.** `feat(fork): start a Claude tab from a Jira issue`

### Task 11: FORK.md, a dev build, Jan's check, install

**Files:**
- Modify: `FORK.md`. Extend "What the fork changes" with a paragraph on links, chips, the rail and the four new fork files, and the "Claude permissions" note from Task 4. Check that every hook row from Tasks 2-10 is present. Add these items to "Rebase onto a new release" step 5:
  - `TerminalEvent::AgentSessionChanged` still fires on every recorded-conversation change;
  - `apply_projected_agent_metadata` still sees Stop with `transcript_path`;
  - `capabilities_value` still lists `fork.link`.

- [ ] **Step 1: Build the dev bundle** as FORK.md "Dev build" says, with runtime shaders, `scripts/bundle-macos.sh --version 0.20.0 --arch aarch64` and the ad-hoc `codesign`.
- [ ] **Step 2: Jan's manual check** on `PANEFLOW_HOME=~/.paneflow-fork-dev`. Note: the dev app's MCP and skill come from `~/.paneflow/bin`, so the tool calls in check 3 need the installed fork. Run 3 after the install, or point a test Claude at `~/.paneflow-fork-dev/bin/paneflow-mcp` by hand.
  1. Settings > Jira: save the site, email and token. `Test connection` reports the matching count. Quit and reopen: the token is still there. macOS may ask for keychain access once per new build.
  2. `⌘⌥J` and the title-bar button toggle the rail. Opening it closes the sessions rail and the other way round. Its open state survives a restart.
  3. Click an issue. A Claude tab opens in the selected project, titled `KEY summary`, with the Jira chip at once, and Claude starts on the first message. Click the same issue again: you land on that tab. Drag it onto another project: a new tab opens there.
  4. In a Claude tab, ask Claude to work on another issue and to open a PR (or link an existing one). The chips read `KEY +1` and `#n`. Clicking each opens the dropdown or the browser. ✕ removes a link, and it stays removed after a turn.
  5. Have Claude enter a worktree on a `feature/<KEY>-…` branch with an open PR. After its next turn, the tab shows that key and PR. In the main checkout, nothing comes from the branch.
  6. Quit with "Stop everything and quit" and reopen. Waiting tabs show their chips. After `/clear` in a tab, the links stay.
  7. With a narrow sidebar the chips shrink to counts and the status badge stays whole. Light theme is readable.
  8. Remove the token: the rail shows `Connect Jira…`, chips keep their keys, and no request is made (check `RUST_LOG=debug`).
- [ ] **Step 3: Install, after asking Jan.** Follow FORK.md "Switch-over" with the previous build kept as `~/Applications/PaneFlow-fork-previous.app`. Then run `paneflow integrations install claude-code` from the installed app, so the new MCP tools and the `paneflow-links` skill are in place. Note the date and commit on FORK.md's "Installed on" line.
- [ ] **Step 4: Commit.** `docs(fork): record the Jira issues and pull requests install`
