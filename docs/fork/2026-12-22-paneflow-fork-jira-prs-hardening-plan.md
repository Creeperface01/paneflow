# Jira issues and pull requests hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the five security gaps the reviews found in the merged Jira issues and pull requests feature.

**Architecture:** Each fix lives where its input enters: the text cleaner in `crates/paneflow-fork/src/text.rs`, PR URL parsing in `crates/paneflow-fork/src/links.rs`, the branch lookup in `src-app/src/app/fork_branch_links.rs`, the token source in `src-app/src/app/fork_jira.rs`, and masking in the shared `src-app/src/widgets/text_input.rs`.

**Tech Stack:** Rust 1.98.0, GPUI (Zed rev 703b5ac3), `gh` and `git` CLIs.

**Spec:** `docs/fork/2026-12-22-paneflow-fork-jira-prs-hardening-design.md`

## Global Constraints

- No comments in Rust source; intent goes in names, types and tests.
- In any file with a `mod tests`, declare every new item before that module.
- No wall-clock assertion in a test (`scripts/check-test-wallclock.sh`).
- The GPUI render thread never blocks: git and gh run inside `smol::unblock`; the only synchronous read added is gh's `hosts.yml` in the launch bootstrap, before the app loop starts.
- Every edit to an upstream file adds or updates its row in FORK.md's hook-points table (`File | Function | Why`); fork-owned files are `crates/paneflow-fork/**`, `src-app/src/app/fork_*.rs`, `src-app/src/app/sidebar/fork_*.rs`, `src-app/src/app/ipc_handler/fork_link.rs`, `src-app/src/settings/tabs/fork_jira.rs`.
- Every cargo invocation passes `--locked`. No new dependency.
- The Jira token never appears in a file, log, error, toast, argument, pane env, accessibility value, input-method reply or clipboard.
- git runs through `crate::workspace::git::{GitLocation, git_stdout}` (`GitProfile::Probe`); gh through `paneflow_process::run_with_timeout` with `space_env::subprocess_env`.
- Commits: `fix(fork): <description>`, plain, no trailers, no AI attribution.
- Gates before handing back: `cargo fmt --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo clippy -p paneflow-app --all-targets --locked --features gpui_platform/runtime_shaders -- -D warnings`; `cargo nextest run -p <touched crates> --locked`.

## Review Focus

1. A GitHub Enterprise user whose host is in gh's `hosts.yml` still gets PR chips, and a saved link on a host that is no longer trusted is dropped on load without losing that conversation's other links. (Task 2 tests.)
2. A branch that was never pushed has no push remote: only same-repository PRs are kept, a stranger's same-named fork PR is dropped, and the user's own fork-to-upstream PR is kept once the branch has a push remote. (Task 3 tests.)
3. Changing the site in Settings while the env token is in use stops using it at once, and changing it back resumes it, with no request to the other site in between. (Task 4 tests.)
4. A masked field still lines up its caret, selection and input-method underline with the stars, and pasting a token keeps its existing trim. (Task 5 tests.)
5. A summary smuggling tag characters is clean in the rail, the tab title, the chip tooltip and Claude's first message. (Task 1 tests.)

---

### Task 1: Strip every invisible character

**Files:**
- Modify: `crates/paneflow-fork/src/text.rs`
- Modify: `crates/paneflow-fork/src/jira.rs` (`first_message`)

**Interfaces:**
- Produces: `pub fn is_invisible(c: char) -> bool` (replaces the private `is_bidi_or_zero_width`), `pub fn strip_hidden(raw: &str) -> String` (drops every `is_invisible` char and every control char), `clean_line` unchanged in signature.

- [ ] **Step 1: Write the failing tests** in `text.rs`'s `mod tests`:
  - `every_default_ignorable_range_is_stripped`: for each range below, both endpoints are removed by `clean_line(&format!("a{c}b"), 255)` giving `"ab"`, and by `strip_hidden`.
    `U+00AD`, `U+034F`, `U+061C`, `U+115F–U+1160`, `U+17B4–U+17B5`, `U+180B–U+180F`, `U+200B–U+200F`, `U+202A–U+202E`, `U+2060–U+206F`, `U+3164`, `U+FE00–U+FE0F`, `U+FEFF`, `U+FFA0`, `U+FFF0–U+FFFB`, `U+1BCA0–U+1BCA3`, `U+1D173–U+1D17A`, `U+E0000–U+E0FFF`.
  - `tag_smuggled_text_comes_out_clean`: `clean_line("Fix\u{E0049}\u{E0047}\u{E004E} login", 255) == "Fix login"`.
  - `visible_text_is_kept`: `clean_line("Café 日本 😀 a-b", 255)` is unchanged.
  In `jira.rs`'s tests: `first_message_strips_hidden_text_from_summary_and_template`: with template `"Work on {key}\u{200B}: {summary}"`, key `ABC-1`, summary `"Fix\u{E0041} login\u{00AD}"`, the result is `"Work on ABC-1: Fix login"`.
- [ ] **Step 2: Run them to see them fail.** `cargo nextest run -p paneflow-fork --locked`.
- [ ] **Step 3: Implement.** `is_invisible` matches exactly the ranges above. `clean_line` uses it in place of the old check. In `first_message`, the summary filter drops `is_invisible` chars as well as control chars, and the filled message is returned through `strip_hidden`.
- [ ] **Step 4: Run the tests to see them pass**, then the gates.
- [ ] **Step 5: Commit** `fix(fork): strip every invisible character from Jira text and the first message`.

### Task 2: Trust only GitHub hosts gh knows

**Files:**
- Modify: `crates/paneflow-fork/src/links.rs`
- Modify: `src-app/src/app/fork_branch_links.rs` (launch helper and the hosts file path)
- Modify: `src-app/src/launch.rs` (one call after `take_env_token_before_threads`)
- Modify: `FORK.md` (the `launch.rs` hook row; the paragraph at the top on what the fork changes)

**Interfaces:**
- Produces in `paneflow_fork::links`:
  - `pub const GITHUB_HOST: &str = "github.com";`
  - `pub fn trust_pr_hosts(hosts: Vec<String>)`: stores the list in a process-wide `OnceLock` once; later calls are ignored.
  - `impl PrUrl { pub fn parse_with_hosts(raw: &str, trusted: &[String]) -> Option<PrUrl> }`: today's `parse` plus the rule that the lowercased host must equal `GITHUB_HOST` or one of `trusted`.
  - `PrUrl::parse(raw)` becomes `parse_with_hosts(raw, <the stored list, empty when unset>)`; its callers do not change.
  - `pub fn gh_config_hosts(text: &str) -> Vec<String>`: the top-level keys of a gh `hosts.yml`. A key line starts with no whitespace, `#` or `-`, and has the shape `<key>:` with optional trailing spaces or a `#` comment. Surrounding `'` or `"` are stripped and the key is lowercased. Keys that fail the host character rule of `parse` are skipped.
- Produces in `fork_branch_links`: `pub(crate) fn trust_gh_hosts_at_launch()`, and a pure `fn gh_hosts_path(var: impl Fn(&str) -> Option<std::ffi::OsString>, home: Option<std::path::PathBuf>, windows: bool) -> Option<std::path::PathBuf>`. The order is gh's own: `GH_CONFIG_DIR/hosts.yml`, then `XDG_CONFIG_HOME/gh/hosts.yml`, then on Windows `AppData/GitHub CLI/hosts.yml`, then `<home>/.config/gh/hosts.yml`. The launch helper reads at most 64 KiB of that file. Any error counts as no hosts. It adds `GH_HOST` when set and valid, then calls `trust_pr_hosts`.

- [ ] **Step 1: Write the failing tests.**
  - `links.rs`: `only_trusted_hosts_parse`: `parse_with_hosts("https://github.com/o/r/pull/1", &[])` is `Some`; `parse_with_hosts("https://evil.example/o/r/pull/1", &[])` is `None`; `parse_with_hosts("https://GHE.Corp.example/o/r/pull/1", &["ghe.corp.example".into()])` is `Some` with host `ghe.corp.example`.
  - `links.rs`: `gh_config_hosts_reads_top_level_keys`: for `"github.com:\n    users:\n        x:\n    user: x\n\"ghe.corp.example\":\n# note\n- bad\nbad host:\n"`, the result is `["github.com", "ghe.corp.example"]`.
  - `links.rs`: `a_saved_link_on_an_untrusted_host_is_dropped_alone`: with no stored hosts, `LinkStore::decode` of a file whose one conversation has a `github.com` PR, an `evil.example` PR and a Jira key keeps the `github.com` PR and the key.
  - `fork_branch_links.rs`: `gh_hosts_path_follows_gh_order`: covers each of the four cases and the `GH_CONFIG_DIR`-beats-`XDG_CONFIG_HOME` case.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** as in Interfaces. In `launch.rs`, call `crate::app::fork_branch_links::trust_gh_hosts_at_launch()` on the line after `take_env_token_before_threads`.
- [ ] **Step 4: Run the tests to see them pass**, then the gates.
- [ ] **Step 5: Commit** `fix(fork): accept pull request links only on GitHub hosts gh knows`.

### Task 3: Keep only the user's own pull requests from a branch

**Files:**
- Modify: `src-app/src/app/fork_branch_links.rs`

**Interfaces:**
- Produces:
  - `const LIST_FIELDS: &str = "number,title,state,isDraft,url,isCrossRepository,headRepositoryOwner";` used by the `gh pr list` command. `GH_FIELDS` stays for `gh pr view`.
  - `pub(crate) fn remote_owner(url: &str) -> Option<String>`: the lowercased first path segment of a remote URL. Accepted forms are `https://`, `http://`, `ssh://` and `git://`, each with an optional `user@` and `:port`, and the scp form `[user@]host:OWNER/REPO`. Anything else, local paths included, gives `None`.
  - `pub(crate) fn own_branch_rows(body: &serde_json::Value, push_owner: Option<&str>) -> serde_json::Value`: keeps the array rows whose `headRepositoryOwner.login`, compared case-insensitively, equals `push_owner` when it is `Some`. When it is `None`, keeps the rows whose `isCrossRepository` is `false`. A row missing the field it is judged by is dropped.
  - Push-owner lookup, run in the same background job as the list: remote = `git config --get branch.<branch>.pushRemote`, else `git config --get remote.pushDefault`, else `git config --get branch.<branch>.remote`, else `origin`. Then `git remote get-url --push <remote>` is passed to `remote_owner`.
- Consumes: `parse_pr_rows` unchanged; the list path filters with `own_branch_rows` before it.

- [ ] **Step 1: Write the failing tests.**
  - `remote_owner_reads_every_url_form`: `https://github.com/Creeperface01/paneflow.git`, `https://user@github.com:443/Owner/repo`, `ssh://git@github.com:22/Owner/repo.git`, `git@github.com:Owner/repo.git`, `git://github.com/Owner/repo` all give their lowercased owner. `/srv/repo.git`, `file:///srv/repo` and `repo` give `None`.
  - `own_branch_rows_keeps_the_push_owners_rows`: with rows owned by `jan` (cross-repository), `stranger` (cross-repository) and `upstream` (same repository), `Some("Jan")` keeps only `jan`, and `None` keeps only `upstream`.
  - `a_row_without_owner_fields_is_dropped`.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** as in Interfaces. Keep the existing per-key backoff, caches and the 4-per-tick cap unchanged.
- [ ] **Step 4: Run the tests to see them pass**, then the gates.
- [ ] **Step 5: Commit** `fix(fork): attach only the user's own pull requests from a branch`.

### Task 4: Bind the environment token to its site

**Files:**
- Modify: `src-app/src/app/fork_jira.rs`
- Modify: `src-app/src/settings/tabs/fork_jira.rs`
- Modify: `FORK.md` (the top paragraph, the `launch.rs` and `bootstrap.rs` rows)

**Interfaces:**
- Produces:
  - `pub(crate) const SITE_ENV: &str = "PANEFLOW_JIRA_SITE";`.
  - `take_env_token_before_threads` also captures `SITE_ENV`, normalized with `paneflow_fork::jira::normalize_site`, into its own `OnceLock`. The token is still removed from the environment; the site is not secret and stays.
  - `fn env_token_for_site(token: Option<&Secret>, env_site: Option<&str>, saved_site: Option<&str>) -> Option<Secret>`: the token only when all three are `Some` and `env_site == saved_site`.
  - The connect path that today prefers `self.env_token` uses `env_token_for_site`. Every place that re-runs connect after the site changes picks the binding up, so a site edit in Settings switches the source at once.
  - `TokenSource` gains `EnvIgnored`: an env token exists but does not match. The connect then goes on to the keychain read as if no env token existed. The settings section shows `PANEFLOW_JIRA_API_TOKEN is ignored: set PANEFLOW_JIRA_SITE to this site to use it.` beside the normal token controls. While it is `EnvIgnored`, a keychain token for the saved site is used normally.
- [ ] **Step 1: Write the failing tests** in `fork_jira.rs`:
  - `env_token_is_used_only_for_its_site`: covers matching, differing, missing env site, missing saved site and missing token.
  - `a_site_edit_moves_off_the_env_token`: drive `ForkJira` through a site commit that differs from the env site and assert the source is `EnvIgnored` and no connection uses the env token; commit the env site again and assert `Env`.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** as in Interfaces. Save stays a no-op for `Env`, as today, and does not block `EnvIgnored`.
- [ ] **Step 4: Run the tests to see them pass**, then the gates.
- [ ] **Step 5: Commit** `fix(fork): use the environment Jira token only for PANEFLOW_JIRA_SITE`.

### Task 5: Mask the token field

**Files:**
- Modify: `src-app/src/widgets/text_input.rs` (upstream)
- Modify: `src-app/src/app/fork_jira.rs` (the token field is built masked)
- Modify: `FORK.md` (new hook row for `widgets/text_input.rs`)

**Interfaces:**
- Produces: `TextInput::masked(mut self) -> Self`, a builder like `with_accessible_name`, and a `masked: bool` field.
- When the field is masked and its content is not empty:
  - The drawn text is `"*"` repeated `content.len()` times, counted in bytes, so every byte offset is identical in content and drawing. The placeholder draws as usual.
  - `aria_value` reports that same star string.
  - Every input-method reply that returns text, such as `text_for_range`, returns the matching slice of the star string. The check comparing `last_layout.text` with the content compares it with the drawn text instead.
  - Copy and cut do nothing: no clipboard write and no deletion. Paste, typing, undo and selection work as today.

- [ ] **Step 1: Write the failing tests** beside the existing ones in `text_input.rs`:
  - `a_masked_input_draws_one_star_per_byte`: after typing `abc€` the painted line's text is `"******"`. The caret's x for the end offset equals the line's x for its end.
  - `a_masked_input_does_not_copy_or_cut`: the clipboard is unchanged after copy and cut, and the value is still the full text.
  - `a_masked_input_answers_input_methods_with_stars`: `text_for_range` over the whole content returns stars.
  - `an_unmasked_input_is_unchanged`: an existing behavior test for the plain input still passes untouched.
- [ ] **Step 2: Run them to see them fail.**
- [ ] **Step 3: Implement** as in Interfaces. In `fork_jira.rs`, build the token input with `.masked()`.
- [ ] **Step 4: Run the tests to see them pass**, then the gates.
- [ ] **Step 5: Commit** `fix(fork): mask the Jira token while it is typed`.

### After the tasks

The whole-branch review runs, then the full gate (`cargo nextest run --workspace --locked --profile ci`, the app suite and `scripts/check-test-wallclock.sh`). Then a dev bundle is built as in FORK.md "Dev build". Jan checks it, and only on his go-ahead is it installed, recorded in FORK.md, merged into `dev` and pushed.
