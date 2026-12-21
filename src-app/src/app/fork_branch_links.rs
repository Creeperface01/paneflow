use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{Context, Entity};
use paneflow_fork::{LinkValue, PrUrl, jira_key_in_branch};

use crate::PaneFlowApp;
use crate::app::fork_links::{ForkLinks, claude_conversation};
use crate::app::pull_request::PrState;
use crate::workspace::Workspace;
use crate::workspace::git::{GitLocation, git_stdout};

const GIT_DEADLINE: Duration = Duration::from_secs(5);
const GIT_STDOUT_CAP: u64 = 4096;
const GH_DEADLINE: Duration = Duration::from_secs(15);
const GH_STDOUT_CAP: u64 = 256 * 1024;
const GH_FIELDS: &str = "number,title,state,isDraft,url";
const BRANCH_PR_LIMIT: &str = "20";
const PR_INFO_TTL: Duration = Duration::from_secs(300);
const GH_BACKOFF: Duration = Duration::from_secs(600);
const FOLLOW_TTL: Duration = Duration::from_secs(300);
const FOLLOWS_PER_TICK: usize = 4;
const PR_FETCHES_PER_TICK: usize = 4;
const TITLE_CHARS: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FolderBranch {
    Skip,
    Branch { checkout: PathBuf, branch: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PrInfo {
    pub url: PrUrl,
    pub title: String,
    pub state: PrState,
}

#[derive(Debug)]
struct PrEntry {
    info: Option<PrInfo>,
    at: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct ForkPrInfo {
    entries: HashMap<String, PrEntry>,
    inflight: HashSet<String>,
    backoff_until: Option<Instant>,
}

impl ForkPrInfo {
    pub(crate) fn get(&self, url: &PrUrl) -> Option<&PrInfo> {
        self.entries.get(&url.url())?.info.as_ref()
    }

    fn store(&mut self, url: &PrUrl, info: Option<PrInfo>, now: Instant) {
        self.entries.insert(url.url(), PrEntry { info, at: now });
    }

    fn is_stale(&self, url: &PrUrl, now: Instant) -> bool {
        self.entries
            .get(&url.url())
            .is_none_or(|entry| now.saturating_duration_since(entry.at) >= PR_INFO_TTL)
    }

    fn backing_off(&self, now: Instant) -> bool {
        self.backoff_until.is_some_and(|until| now < until)
    }

    fn start_backoff(&mut self, now: Instant) {
        self.backoff_until = Some(now + GH_BACKOFF);
    }

    fn retain_shown(&mut self, shown: &HashSet<String>) {
        self.entries.retain(|url, _| shown.contains(url));
    }

    fn due(&self, shown: &[PrUrl], now: Instant) -> Vec<PrUrl> {
        if self.backing_off(now) {
            return Vec::new();
        }
        let mut due: Vec<PrUrl> = Vec::new();
        for url in shown {
            if due.len() == PR_FETCHES_PER_TICK {
                break;
            }
            if self.is_stale(url, now) && !self.inflight.contains(&url.url()) && !due.contains(url)
            {
                due.push(url.clone());
            }
        }
        due
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let a = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    a == b
}

fn git_text(cwd: &Path, args: &[&str]) -> Option<String> {
    let bytes = git_stdout(cwd, args, GIT_DEADLINE, GIT_STDOUT_CAP)?;
    let text = String::from_utf8(bytes).ok()?;
    let text = text.trim();
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| text.to_string())
}

fn default_branches(checkout: &Path) -> Vec<String> {
    let origin = git_text(
        checkout,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    );
    match origin
        .as_deref()
        .and_then(|name| name.strip_prefix("origin/"))
    {
        Some(name) if !name.is_empty() => vec![name.to_string()],
        _ => vec!["main".to_string(), "master".to_string()],
    }
}

pub(crate) fn folder_branch(folder: &Path, shared_checkout: &Path) -> FolderBranch {
    let Some(cwd) = folder.to_str() else {
        return FolderBranch::Skip;
    };
    let location = GitLocation::probe(cwd);
    if location.git_dir.is_none() {
        return FolderBranch::Skip;
    }
    let checkout = location.worktree_root;
    if same_dir(&checkout, shared_checkout) {
        return FolderBranch::Skip;
    }
    let Some(branch) = git_text(&checkout, &["symbolic-ref", "--quiet", "--short", "HEAD"]) else {
        return FolderBranch::Skip;
    };
    if default_branches(&checkout).contains(&branch) {
        return FolderBranch::Skip;
    }
    FolderBranch::Branch { checkout, branch }
}

pub(crate) fn parse_pr_rows(body: &serde_json::Value) -> Vec<PrInfo> {
    body.as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter_map(|row| {
            let url = PrUrl::parse(row.get("url")?.as_str()?)?;
            let draft = row.get("isDraft").and_then(serde_json::Value::as_bool) == Some(true);
            let state = match row.get("state")?.as_str()? {
                "OPEN" if draft => PrState::Draft,
                "OPEN" => PrState::Open,
                "MERGED" => PrState::Merged,
                "CLOSED" => PrState::Closed,
                _ => return None,
            };
            let title = row
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let title: String = title
                .chars()
                .filter(|c| !c.is_control())
                .take(TITLE_CHARS)
                .collect();
            Some(PrInfo {
                url,
                title: crate::markdown::strip_bidi_zero_width(title)
                    .trim()
                    .to_string(),
                state,
            })
        })
        .collect()
}

fn gh_command(space_env: &[(String, String)]) -> std::process::Command {
    let mut cmd = std::process::Command::new("gh");
    cmd.env("GH_PAGER", "")
        .env("NO_COLOR", "1")
        .envs(space_env.iter().map(|(key, value)| (key, value)));
    cmd
}

fn branch_command(
    checkout: &Path,
    branch: &str,
    space_env: &[(String, String)],
) -> std::process::Command {
    let mut cmd = gh_command(space_env);
    cmd.current_dir(checkout).args([
        "pr",
        "list",
        "--head",
        branch,
        "--state",
        "all",
        "--json",
        GH_FIELDS,
        "--limit",
        BRANCH_PR_LIMIT,
    ]);
    cmd
}

fn view_command(url: &PrUrl, space_env: &[(String, String)]) -> std::process::Command {
    let mut cmd = gh_command(space_env);
    cmd.args(["pr", "view", &url.url(), "--json", GH_FIELDS]);
    cmd
}

fn run_gh(cmd: std::process::Command) -> Result<serde_json::Value, ()> {
    let out =
        paneflow_process::run_with_timeout(cmd, GH_DEADLINE, GH_STDOUT_CAP).map_err(|_| ())?;
    if !out.status.success() {
        log::debug!("gh failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        return Err(());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| ())
}

fn branch_pull_requests(
    checkout: &Path,
    branch: &str,
    space_env: &[(String, String)],
) -> Result<Vec<PrInfo>, ()> {
    run_gh(branch_command(checkout, branch, space_env)).map(|body| parse_pr_rows(&body))
}

fn pull_request_info(url: &PrUrl, space_env: &[(String, String)]) -> Result<Option<PrInfo>, ()> {
    let body = run_gh(view_command(url, space_env))?;
    Ok(parse_pr_rows(&serde_json::Value::Array(vec![body]))
        .into_iter()
        .next())
}

struct FollowRead {
    folder: FolderBranch,
    prs: Option<Result<Vec<PrInfo>, ()>>,
}

fn read_follow(
    folder: &Path,
    shared_checkout: &Path,
    space_env: &[(String, String)],
    run_gh: bool,
) -> FollowRead {
    let folder = folder_branch(folder, shared_checkout);
    let prs = match &folder {
        FolderBranch::Branch { checkout, branch } if run_gh => {
            Some(branch_pull_requests(checkout, branch, space_env))
        }
        _ => None,
    };
    FollowRead { folder, prs }
}

fn due_follows(links: &ForkLinks, live: &[(String, u64)], now: Instant) -> Vec<(String, u64)> {
    live.iter()
        .filter(|(conversation, _)| {
            links
                .store()
                .get(conversation)
                .is_some_and(|held| held.folder().is_some())
                && !links.is_following(conversation)
                && links
                    .followed_age(conversation, now)
                    .is_none_or(|age| age >= FOLLOW_TTL)
        })
        .take(FOLLOWS_PER_TICK)
        .cloned()
        .collect()
}

impl PaneFlowApp {
    pub(crate) fn fork_pr_info(&self, url: &PrUrl) -> Option<&PrInfo> {
        self.fork_links.pr_info.get(url)
    }

    fn fork_surface_context(
        &self,
        surface: u64,
        cx: &gpui::App,
    ) -> Option<(PathBuf, Vec<(String, String)>)> {
        let ws = self
            .workspaces
            .iter()
            .find(|ws| holds_surface(ws, surface, cx))?;
        Some((
            ws.worktree_root.clone(),
            crate::space_env::subprocess_env(&self.cached_config, ws.space.as_ref()),
        ))
    }

    pub(crate) fn fork_follow_folder(
        &mut self,
        conversation: &str,
        surface: u64,
        cx: &mut Context<Self>,
    ) {
        if !self.fork_links.begin_follow(conversation) {
            return;
        }
        let folder = self
            .fork_links
            .store()
            .get(conversation)
            .and_then(|held| held.folder())
            .map(PathBuf::from);
        let context = self.fork_surface_context(surface, cx);
        let (Some(folder), Some((shared, space_env))) = (folder, context) else {
            self.fork_links.finish_follow(conversation);
            return;
        };
        let run_gh = !self.fork_links.pr_info.backing_off(Instant::now());
        let conversation = conversation.to_string();
        cx.spawn(async move |this, cx| {
            let read =
                smol::unblock(move || read_follow(&folder, &shared, &space_env, run_gh)).await;
            let _ = this.update(cx, |app, cx| {
                app.fork_follow_applied(&conversation, surface, read, cx);
            });
        })
        .detach();
    }

    fn fork_follow_applied(
        &mut self,
        conversation: &str,
        surface: u64,
        read: FollowRead,
        cx: &mut Context<Self>,
    ) {
        let rerun = self.fork_links.finish_follow(conversation);
        let now = Instant::now();
        self.fork_links.note_followed(conversation, now);
        let mut values: Vec<LinkValue> = Vec::new();
        match read.folder {
            FolderBranch::Skip => self.fork_links.forget_branch(conversation),
            FolderBranch::Branch { branch, .. } => {
                match read.prs {
                    Some(Ok(rows)) => {
                        for info in rows {
                            values.push(LinkValue::Pr(info.url.clone()));
                            self.fork_links
                                .pr_info
                                .store(&info.url.clone(), Some(info), now);
                        }
                        self.fork_links.set_followed_branch(conversation, &branch);
                    }
                    failed => {
                        if matches!(failed, Some(Err(()))) {
                            self.fork_links.pr_info.start_backoff(now);
                        }
                        if self.fork_links.followed_branch(conversation) == Some(branch.as_str())
                            && let Some(held) = self.fork_links.store().get(conversation)
                        {
                            values.extend(
                                held.pull_requests().into_iter().cloned().map(LinkValue::Pr),
                            );
                        }
                    }
                }
                if let Some(key) = jira_key_in_branch(&branch) {
                    let already = self
                        .fork_links
                        .store()
                        .get(conversation)
                        .is_some_and(|held| held.jira_keys().iter().any(|held| **held == key));
                    match self.fork_jira_confirmed(&key, cx) {
                        Some(true) => values.push(LinkValue::Jira(key)),
                        Some(false) => {}
                        None => {
                            self.fork_links
                                .await_key(key.as_str(), conversation, surface);
                            if already {
                                values.push(LinkValue::Jira(key));
                            }
                        }
                    }
                }
            }
        }
        let changed = self
            .fork_links
            .store_mut()
            .entry(conversation)
            .set_branch(values);
        if changed {
            self.fork_persist_links(cx);
        }
        cx.notify();
        if rerun {
            self.fork_follow_folder(conversation, surface, cx);
        }
    }

    fn fork_live_conversations(&self, cx: &gpui::App) -> Vec<(String, u64)> {
        let mut live: Vec<(String, u64)> = Vec::new();
        for ws in &self.workspaces {
            for pane in ws.collect_panes() {
                for terminal in pane.read(cx).terminals() {
                    if let Some(id) = claude_conversation(terminal, cx)
                        && !live.iter().any(|(held, _)| *held == id)
                    {
                        live.push((id, terminal.entity_id().as_u64()));
                    }
                }
            }
        }
        live
    }

    pub(crate) fn fork_refresh_branch_links(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let live = self.fork_live_conversations(cx);
        for (conversation, surface) in due_follows(&self.fork_links, &live, now) {
            self.fork_follow_folder(&conversation, surface, cx);
        }
        let mut shown: Vec<PrUrl> = Vec::new();
        let mut envs: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for ws in &self.workspaces {
            let space_env =
                crate::space_env::subprocess_env(&self.cached_config, ws.space.as_ref());
            for tab in ws.tabs() {
                for url in self.fork_tab_links(ws, tab, cx).prs {
                    envs.entry(url.url()).or_insert_with(|| space_env.clone());
                    if !shown.contains(&url) {
                        shown.push(url);
                    }
                }
            }
        }
        let names: HashSet<String> = shown.iter().map(PrUrl::url).collect();
        self.fork_links.pr_info.retain_shown(&names);
        for url in self.fork_links.pr_info.due(&shown, now) {
            let space_env = envs.get(&url.url()).cloned().unwrap_or_default();
            self.fork_fetch_pr_info(url, space_env, cx);
        }
    }

    fn fork_fetch_pr_info(
        &mut self,
        url: PrUrl,
        space_env: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.fork_links.pr_info.inflight.insert(url.url());
        cx.spawn(async move |this, cx| {
            let asked = url.clone();
            let read = smol::unblock(move || pull_request_info(&asked, &space_env)).await;
            let _ = this.update(cx, |app, cx| {
                let now = Instant::now();
                app.fork_links.pr_info.inflight.remove(&url.url());
                match read {
                    Ok(info) => {
                        app.fork_links.pr_info.store(&url, info, now);
                        cx.notify();
                    }
                    Err(()) => app.fork_links.pr_info.start_backoff(now),
                }
            });
        })
        .detach();
    }
}

fn holds_surface(ws: &Workspace, surface: u64, cx: &gpui::App) -> bool {
    ws.collect_panes().iter().any(|pane| {
        pane.read(cx)
            .terminals()
            .any(|terminal: &Entity<crate::terminal::TerminalView>| {
                terminal.entity_id().as_u64() == surface
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_fixture::{committed_repo, run};

    fn repo(tmp: &tempfile::TempDir) -> PathBuf {
        let root = tmp.path().join("repo");
        committed_repo(&root, &[("a.txt", "a\n")]);
        std::fs::canonicalize(root).expect("canonical root")
    }

    fn pr_url(number: u64) -> PrUrl {
        PrUrl::parse(&format!("https://github.com/o/r/pull/{number}")).expect("pr")
    }

    #[test]
    fn a_claude_worktree_inside_the_project_folder_is_not_the_shared_checkout() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = repo(&tmp);
        run(
            &root,
            &[
                "worktree",
                "add",
                ".claude/worktrees/x",
                "-b",
                "feature/CXMDEV-7-x",
            ],
        );
        let worktree = root.join(".claude/worktrees/x");
        let deep = worktree.join("sub");
        std::fs::create_dir_all(&deep).expect("sub");
        for folder in [&worktree, &deep] {
            match folder_branch(folder, &root) {
                FolderBranch::Branch { checkout, branch } => {
                    assert_eq!(branch, "feature/CXMDEV-7-x");
                    assert_eq!(
                        std::fs::canonicalize(checkout).expect("checkout"),
                        std::fs::canonicalize(&worktree).expect("worktree")
                    );
                }
                other => panic!("expected a branch, got {other:?}"),
            }
        }
    }

    #[test]
    fn the_shared_checkout_and_the_default_branch_are_skipped() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = repo(&tmp);
        run(&root, &["switch", "-q", "-c", "feature/CXMDEV-9-y"]);
        std::fs::create_dir_all(root.join("src")).expect("src");
        assert_eq!(folder_branch(&root, &root), FolderBranch::Skip);
        assert_eq!(folder_branch(&root.join("src"), &root), FolderBranch::Skip);
        run(&root, &["switch", "-q", "main"]);

        let other = tmp.path().join("other");
        run(
            &root,
            &[
                "worktree",
                "add",
                other.to_str().expect("utf8"),
                "-b",
                "master",
            ],
        );
        assert_eq!(folder_branch(&other, &root), FolderBranch::Skip);

        run(
            &root,
            &[
                "worktree",
                "remove",
                "--force",
                other.to_str().expect("utf8"),
            ],
        );
        run(&root, &["branch", "-q", "-D", "master"]);
        run(
            &root,
            &["update-ref", "refs/remotes/origin/develop", "HEAD"],
        );
        run(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        run(
            &root,
            &[
                "worktree",
                "add",
                other.to_str().expect("utf8"),
                "-b",
                "develop",
            ],
        );
        assert_eq!(folder_branch(&other, &root), FolderBranch::Skip);

        let third = tmp.path().join("third");
        run(
            &root,
            &[
                "worktree",
                "add",
                third.to_str().expect("utf8"),
                "-b",
                "main2",
            ],
        );
        assert!(matches!(
            folder_branch(&third, &root),
            FolderBranch::Branch { .. }
        ));
        assert_eq!(
            folder_branch(&tmp.path().join("not-a-repo"), &root),
            FolderBranch::Skip
        );
    }

    #[test]
    fn a_detached_head_is_skipped() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = repo(&tmp);
        let detached = tmp.path().join("detached");
        run(
            &root,
            &[
                "worktree",
                "add",
                "--detach",
                detached.to_str().expect("utf8"),
            ],
        );
        assert_eq!(folder_branch(&detached, &root), FolderBranch::Skip);
    }

    #[test]
    fn pr_rows_parse_with_draft_as_its_own_state() {
        let body = serde_json::json!([
            {"number": 1, "title": "Open one", "state": "OPEN", "isDraft": false, "url": "https://github.com/o/r/pull/1"},
            {"number": 2, "title": "Drafty\u{7}\u{202e}", "state": "OPEN", "isDraft": true, "url": "https://github.com/o/r/pull/2"},
            {"number": 3, "title": "Done", "state": "MERGED", "isDraft": false, "url": "https://github.com/o/r/pull/3"},
            {"number": 4, "title": "Shut", "state": "CLOSED", "isDraft": false, "url": "https://github.com/o/r/pull/4"},
            {"number": 5, "title": "Odd", "state": "WEIRD", "isDraft": false, "url": "https://github.com/o/r/pull/5"},
            {"number": 6, "title": "Bad url", "state": "OPEN", "isDraft": false, "url": "http://evil/x"}
        ]);
        let rows = parse_pr_rows(&body);
        let seen: Vec<(u64, String, PrState)> = rows
            .iter()
            .map(|row| (row.url.number(), row.title.clone(), row.state))
            .collect();
        assert_eq!(
            seen,
            vec![
                (1, "Open one".to_string(), PrState::Open),
                (2, "Drafty".to_string(), PrState::Draft),
                (3, "Done".to_string(), PrState::Merged),
                (4, "Shut".to_string(), PrState::Closed),
            ]
        );
        assert!(parse_pr_rows(&serde_json::json!({"not": "a list"})).is_empty());
    }

    fn command_env(command: &std::process::Command) -> Vec<(String, Option<String>)> {
        command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect()
    }

    fn args(command: &std::process::Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_branch_lookup_runs_gh_in_the_checkout_under_the_space_allowlist() {
        let mut config = paneflow_config::schema::PaneFlowConfig::default();
        let work = paneflow_config::schema::SpaceId::new();
        config.spaces.push(paneflow_config::schema::SpaceConfig {
            id: work.clone(),
            name: "Work".to_string(),
            color: None,
            avatar: None,
            env: [("GH_CONFIG_DIR", "/work/gh"), ("NOT_ALLOWLISTED", "leak")]
                .into_iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
        });
        let space_env = crate::space_env::subprocess_env(&config, Some(&work));
        let command = branch_command(Path::new("/repo"), "feature/x", &space_env);
        assert_eq!(command.get_current_dir(), Some(Path::new("/repo")));
        assert_eq!(
            args(&command),
            [
                "pr",
                "list",
                "--head",
                "feature/x",
                "--state",
                "all",
                "--json",
                "number,title,state,isDraft,url",
                "--limit",
                "20"
            ]
        );
        let env = command_env(&command);
        assert!(env.contains(&("GH_CONFIG_DIR".to_string(), Some("/work/gh".to_string()))));
        assert!(env.contains(&("GH_PAGER".to_string(), Some(String::new()))));
        assert!(env.contains(&("NO_COLOR".to_string(), Some("1".to_string()))));
        assert!(env.iter().all(|(key, _)| key != "NOT_ALLOWLISTED"));

        let view = view_command(&pr_url(9), &space_env);
        assert_eq!(
            args(&view),
            [
                "pr",
                "view",
                "https://github.com/o/r/pull/9",
                "--json",
                "number,title,state,isDraft,url"
            ]
        );
    }

    #[test]
    fn a_failing_gh_backs_off_for_ten_minutes_and_stops_every_lookup() {
        let start = Instant::now();
        let mut cache = ForkPrInfo::default();
        let shown = [pr_url(1)];
        assert_eq!(cache.due(&shown, start), vec![pr_url(1)]);
        cache.start_backoff(start);
        assert!(cache.backing_off(start + Duration::from_secs(599)));
        assert!(
            cache
                .due(&shown, start + Duration::from_secs(599))
                .is_empty()
        );
        assert!(!cache.backing_off(start + Duration::from_secs(600)));
        assert_eq!(
            cache.due(&shown, start + Duration::from_secs(600)),
            vec![pr_url(1)]
        );
    }

    #[test]
    fn a_tick_asks_for_at_most_four_stale_pull_requests() {
        let start = Instant::now();
        let mut cache = ForkPrInfo::default();
        let shown: Vec<PrUrl> = (1..=7).map(pr_url).collect();
        assert_eq!(cache.due(&shown, start).len(), 4);
        cache.inflight.insert(pr_url(1).url());
        assert_eq!(cache.due(&shown, start)[0], pr_url(2));
        let info = PrInfo {
            url: pr_url(2),
            title: "t".to_string(),
            state: PrState::Open,
        };
        cache.store(&pr_url(2), Some(info.clone()), start);
        assert!(
            !cache
                .due(&shown, start + Duration::from_secs(299))
                .contains(&pr_url(2))
        );
        assert!(
            cache
                .due(&shown, start + Duration::from_secs(300))
                .contains(&pr_url(2))
        );
        assert_eq!(cache.get(&pr_url(2)), Some(&info));
        cache.retain_shown(&HashSet::new());
        assert_eq!(cache.get(&pr_url(2)), None);
    }

    #[test]
    fn a_tick_follows_at_most_four_conversations_whose_branch_links_are_old() {
        let start = Instant::now();
        let mut links = ForkLinks::load(None);
        let live: Vec<(String, u64)> = (0..7).map(|n| (format!("c{n}"), n)).collect();
        for (id, _) in &live {
            links
                .store_mut()
                .entry(id)
                .set_folder(Some("/w/f".to_string()));
        }
        links.store_mut().entry("c7").set_folder(None);
        let mut with_unfoldered = live.clone();
        with_unfoldered.insert(0, ("c7".to_string(), 7));
        let due = due_follows(&links, &with_unfoldered, start);
        assert_eq!(
            due.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            vec!["c0", "c1", "c2", "c3"]
        );
        links.note_followed("c0", start);
        assert!(links.begin_follow("c1"));
        let due = due_follows(&links, &live, start + Duration::from_secs(299));
        assert_eq!(
            due.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
            vec!["c2", "c3", "c4", "c5"]
        );
        let due = due_follows(&links, &live, start + Duration::from_secs(300));
        assert_eq!(due[0].0, "c0");
    }
}
