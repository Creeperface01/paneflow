use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{Context, Entity};
use paneflow_fork::{
    JiraKey, LinkValue, PrUrl, clean_line, gh_config_hosts, jira_key_in_branch, trust_pr_hosts,
};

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
const LIST_FIELDS: &str = "number,title,state,isDraft,url,isCrossRepository,headRepositoryOwner";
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
    list_ok: HashMap<ListKey, (Instant, Vec<PrUrl>)>,
    list_failed: HashMap<ListKey, Instant>,
    view_failed: HashMap<String, Instant>,
}

type ListKey = (String, String);

fn list_key(checkout: &Path, branch: &str) -> ListKey {
    (checkout.to_string_lossy().into_owned(), branch.to_string())
}

#[derive(Clone, Debug, Default)]
struct ListGate {
    global: bool,
    skip: HashSet<ListKey>,
    fresh: HashMap<ListKey, Vec<PrUrl>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GhError {
    Spawn,
    Failed,
}

#[derive(Debug, PartialEq, Eq)]
enum ListRead {
    Skipped,
    Recent(Vec<PrUrl>),
    Listed(Vec<PrInfo>),
    Failed,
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
        self.view_failed.retain(|url, _| shown.contains(url));
    }

    fn within(at: Option<&Instant>, now: Instant, span: Duration) -> bool {
        at.is_some_and(|at| now.saturating_duration_since(*at) < span)
    }

    fn list_gate(&self, now: Instant) -> ListGate {
        ListGate {
            global: self.backing_off(now),
            skip: self
                .list_failed
                .iter()
                .filter(|(_, at)| Self::within(Some(at), now, GH_BACKOFF))
                .map(|(key, _)| key.clone())
                .collect(),
            fresh: self
                .list_ok
                .iter()
                .filter(|(_, (at, _))| Self::within(Some(at), now, PR_INFO_TTL))
                .map(|(key, (_, rows))| (key.clone(), rows.clone()))
                .collect(),
        }
    }

    fn note_list_ok(&mut self, key: ListKey, rows: Vec<PrUrl>, now: Instant) {
        self.list_failed.remove(&key);
        self.list_ok.insert(key, (now, rows));
    }

    fn note_list_failed(&mut self, key: ListKey, now: Instant) {
        self.list_failed.insert(key, now);
    }

    fn note_view_failure(&mut self, url: &PrUrl, now: Instant) {
        self.view_failed.insert(url.url(), now);
        match self.entries.get_mut(&url.url()) {
            Some(entry) => entry.at = now,
            None => self.store(url, None, now),
        }
    }

    fn prune(&mut self, now: Instant) {
        self.list_ok
            .retain(|_, (at, _)| Self::within(Some(at), now, PR_INFO_TTL));
        self.list_failed
            .retain(|_, at| Self::within(Some(at), now, GH_BACKOFF));
        self.view_failed
            .retain(|_, at| Self::within(Some(at), now, GH_BACKOFF));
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
            if self.is_stale(url, now)
                && !self.inflight.contains(&url.url())
                && !Self::within(self.view_failed.get(&url.url()), now, GH_BACKOFF)
                && !due.contains(url)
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
            Some(PrInfo {
                url,
                title: clean_line(title, TITLE_CHARS),
                state,
            })
        })
        .collect()
}

pub(crate) fn remote_owner(url: &str) -> Option<String> {
    let url = url.trim();
    let path = match url.split_once("://") {
        Some((scheme, rest)) => {
            if !matches!(scheme, "https" | "http" | "ssh" | "git") {
                return None;
            }
            rest.split_once('/')?.1
        }
        None => {
            let (host, path) = url.split_once(':')?;
            let drive_letter = host.len() == 1 && host.chars().all(|c| c.is_ascii_alphabetic());
            if host.is_empty() || host.contains(['/', '\\']) || drive_letter {
                return None;
            }
            path
        }
    };
    let (owner, repo) = path.trim_start_matches('/').split_once('/')?;
    (!owner.is_empty() && !repo.is_empty()).then(|| owner.to_lowercase())
}

pub(crate) fn own_branch_rows(
    body: &serde_json::Value,
    push_owner: Option<&str>,
) -> serde_json::Value {
    let rows = body.as_array().map_or(&[][..], Vec::as_slice);
    serde_json::Value::Array(
        rows.iter()
            .filter(|row| match push_owner {
                Some(owner) => row
                    .get("headRepositoryOwner")
                    .and_then(|head| head.get("login"))
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|login| login.eq_ignore_ascii_case(owner)),
                None => {
                    row.get("isCrossRepository")
                        .and_then(serde_json::Value::as_bool)
                        == Some(false)
                }
            })
            .cloned()
            .collect(),
    )
}

fn push_owner(checkout: &Path, branch: &str) -> Option<String> {
    let remote = [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".to_string(),
        format!("branch.{branch}.remote"),
    ]
    .iter()
    .find_map(|key| git_text(checkout, &["config", "--get", key]))
    .unwrap_or_else(|| "origin".to_string());
    let url = git_text(checkout, &["remote", "get-url", "--push", &remote])?;
    remote_owner(&url)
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
        LIST_FIELDS,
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

fn run_gh(cmd: std::process::Command) -> Result<serde_json::Value, GhError> {
    let out = paneflow_process::run_with_timeout(cmd, GH_DEADLINE, GH_STDOUT_CAP)
        .map_err(|_| GhError::Spawn)?;
    if !out.status.success() {
        log::debug!("gh failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        return Err(GhError::Failed);
    }
    serde_json::from_slice(&out.stdout).map_err(|_| GhError::Failed)
}

fn branch_pull_requests(
    checkout: &Path,
    branch: &str,
    space_env: &[(String, String)],
) -> Result<Vec<PrInfo>, GhError> {
    let owner = push_owner(checkout, branch);
    run_gh(branch_command(checkout, branch, space_env))
        .map(|body| parse_pr_rows(&own_branch_rows(&body, owner.as_deref())))
}

fn pull_request_info(
    url: &PrUrl,
    space_env: &[(String, String)],
) -> Result<Option<PrInfo>, GhError> {
    let body = run_gh(view_command(url, space_env))?;
    Ok(parse_pr_rows(&serde_json::Value::Array(vec![body]))
        .into_iter()
        .next())
}

struct FollowRead {
    folder: FolderBranch,
    list: ListRead,
    spawn_failed: bool,
}

fn read_follow(
    folder: &Path,
    shared_checkout: &Path,
    space_env: &[(String, String)],
    gate: &ListGate,
) -> FollowRead {
    let folder = folder_branch(folder, shared_checkout);
    let mut spawn_failed = false;
    let list = match &folder {
        FolderBranch::Branch { checkout, branch }
            if gate.fresh.contains_key(&list_key(checkout, branch)) =>
        {
            ListRead::Recent(gate.fresh[&list_key(checkout, branch)].clone())
        }
        FolderBranch::Branch { checkout, branch }
            if !gate.global && !gate.skip.contains(&list_key(checkout, branch)) =>
        {
            match branch_pull_requests(checkout, branch, space_env) {
                Ok(rows) => ListRead::Listed(rows),
                Err(error) => {
                    spawn_failed = error == GhError::Spawn;
                    ListRead::Failed
                }
            }
        }
        _ => ListRead::Skipped,
    };
    FollowRead {
        folder,
        list,
        spawn_failed,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct BranchValues {
    values: Vec<LinkValue>,
    awaiting: Option<JiraKey>,
}

fn branch_values(
    branch: Option<&str>,
    list: &ListRead,
    held_prs: &[PrUrl],
    held_jira: &[JiraKey],
    followed_branch: Option<&str>,
    mut confirmed: impl FnMut(&JiraKey) -> Option<bool>,
) -> BranchValues {
    let mut out = BranchValues {
        values: Vec::new(),
        awaiting: None,
    };
    let Some(branch) = branch else {
        return out;
    };
    match list {
        ListRead::Listed(rows) => {
            out.values
                .extend(rows.iter().map(|info| LinkValue::Pr(info.url.clone())));
        }
        ListRead::Recent(urls) => {
            out.values.extend(urls.iter().cloned().map(LinkValue::Pr));
        }
        ListRead::Skipped | ListRead::Failed => {
            if followed_branch.is_none_or(|held| held == branch) {
                out.values
                    .extend(held_prs.iter().cloned().map(LinkValue::Pr));
            }
        }
    }
    if let Some(key) = jira_key_in_branch(branch) {
        match confirmed(&key) {
            Some(true) => out.values.push(LinkValue::Jira(key)),
            Some(false) => {}
            None => {
                if held_jira.contains(&key) {
                    out.values.push(LinkValue::Jira(key.clone()));
                }
                out.awaiting = Some(key);
            }
        }
    }
    out
}

fn view_pass_urls(links: &ForkLinks, shown: &[PrUrl]) -> Vec<PrUrl> {
    let following: HashSet<PrUrl> = links
        .following_conversations()
        .filter_map(|id| links.store().get(id))
        .flat_map(|held| held.branch_pull_requests())
        .cloned()
        .collect();
    shown
        .iter()
        .filter(|url| !following.contains(*url))
        .cloned()
        .collect()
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
        let gate = self.fork_links.pr_info.list_gate(Instant::now());
        let conversation = conversation.to_string();
        cx.spawn(async move |this, cx| {
            let read =
                smol::unblock(move || read_follow(&folder, &shared, &space_env, &gate)).await;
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
        let branch = match &read.folder {
            FolderBranch::Skip => None,
            FolderBranch::Branch { branch, .. } => Some(branch.clone()),
        };
        if let FolderBranch::Branch { checkout, branch } = &read.folder {
            let key = list_key(checkout, branch);
            match &read.list {
                ListRead::Listed(rows) => {
                    let urls = rows.iter().map(|info| info.url.clone()).collect();
                    self.fork_links.pr_info.note_list_ok(key, urls, now);
                    for info in rows {
                        self.fork_links
                            .pr_info
                            .store(&info.url.clone(), Some(info.clone()), now);
                    }
                }
                ListRead::Failed if read.spawn_failed => self.fork_links.pr_info.start_backoff(now),
                ListRead::Failed => self.fork_links.pr_info.note_list_failed(key, now),
                ListRead::Recent(_) | ListRead::Skipped => {}
            }
        } else {
            self.fork_links.forget_branch(conversation);
        }
        let (held_prs, held_jira) =
            self.fork_links
                .store()
                .get(conversation)
                .map_or((Vec::new(), Vec::new()), |held| {
                    (
                        held.pull_requests().into_iter().cloned().collect(),
                        held.jira_keys().into_iter().cloned().collect(),
                    )
                });
        let followed = self
            .fork_links
            .followed_branch(conversation)
            .map(str::to_string);
        let decided = branch_values(
            branch.as_deref(),
            &read.list,
            &held_prs,
            &held_jira,
            followed.as_deref(),
            |key| self.fork_jira_confirmed(key, cx),
        );
        if let Some(key) = &decided.awaiting {
            self.fork_links
                .await_key(key.as_str(), conversation, surface);
        }
        if let (Some(branch), ListRead::Listed(_) | ListRead::Recent(_)) = (&branch, &read.list) {
            self.fork_links.set_followed_branch(conversation, branch);
        }
        let values = decided.values;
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
        self.fork_links.pr_info.prune(now);
        let covered = view_pass_urls(&self.fork_links, &shown);
        for url in self.fork_links.pr_info.due(&covered, now) {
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
                    Err(GhError::Spawn) => app.fork_links.pr_info.start_backoff(now),
                    Err(GhError::Failed) => app.fork_links.pr_info.note_view_failure(&url, now),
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

const GH_HOSTS_READ_CAP: u64 = 64 * 1024;

fn gh_hosts_path(
    var: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
    windows: bool,
) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    if let Some(dir) = set("GH_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("hosts.yml"));
    }
    if let Some(dir) = set("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(dir).join("gh").join("hosts.yml"));
    }
    if windows && let Some(dir) = set("AppData") {
        return Some(PathBuf::from(dir).join("GitHub CLI").join("hosts.yml"));
    }
    home.map(|home| home.join(".config").join("gh").join("hosts.yml"))
}

fn read_gh_hosts_file(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(GH_HOSTS_READ_CAP)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn space_var(space_env: &[(String, String)], name: &str) -> Option<OsString> {
    let key = crate::space_env::platform_key(name);
    space_env
        .iter()
        .find(|(defined, _)| *defined == key)
        .map(|(_, value)| OsString::from(value))
}

fn gh_host_var(value: Option<OsString>) -> Option<String> {
    let host = value?.into_string().ok()?;
    gh_config_hosts(&format!("{host}:")).pop()
}

fn gh_hosts_of_envs(
    process_var: &dyn Fn(&str) -> Option<OsString>,
    space_envs: &[Vec<(String, String)>],
    home: Option<PathBuf>,
    windows: bool,
    read: impl Fn(&Path) -> Option<String>,
) -> Vec<String> {
    let mut read_paths: Vec<PathBuf> = Vec::new();
    let mut hosts: Vec<String> = Vec::new();
    let overlays = std::iter::once(&[][..]).chain(space_envs.iter().map(Vec::as_slice));
    for overlay in overlays {
        let var = |name: &str| space_var(overlay, name).or_else(|| process_var(name));
        let mut found = Vec::new();
        if let Some(path) = gh_hosts_path(var, home.clone(), windows)
            && !read_paths.contains(&path)
        {
            found.extend(
                read(&path)
                    .map(|text| gh_config_hosts(&text))
                    .unwrap_or_default(),
            );
            read_paths.push(path);
        }
        found.extend(gh_host_var(var("GH_HOST")));
        for host in found {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
    }
    hosts
}

pub(crate) fn trust_gh_hosts(config: &paneflow_config::schema::PaneFlowConfig) {
    let space_envs: Vec<Vec<(String, String)>> = config
        .spaces
        .iter()
        .map(|space| crate::space_env::subprocess_env(config, Some(&space.id)))
        .collect();
    trust_pr_hosts(gh_hosts_of_envs(
        &|name: &str| std::env::var_os(name),
        &space_envs,
        dirs::home_dir(),
        cfg!(windows),
        read_gh_hosts_file,
    ));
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
    fn gh_hosts_path_follows_gh_order() {
        let home = Some(PathBuf::from("/h"));
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        assert_eq!(
            gh_hosts_path(
                vars(&[("GH_CONFIG_DIR", "/c"), ("XDG_CONFIG_HOME", "/x")]),
                home.clone(),
                false
            ),
            Some(PathBuf::from("/c").join("hosts.yml"))
        );
        assert_eq!(
            gh_hosts_path(vars(&[("XDG_CONFIG_HOME", "/x")]), home.clone(), false),
            Some(PathBuf::from("/x").join("gh").join("hosts.yml"))
        );
        assert_eq!(
            gh_hosts_path(vars(&[("AppData", "/a")]), home.clone(), true),
            Some(PathBuf::from("/a").join("GitHub CLI").join("hosts.yml"))
        );
        assert_eq!(
            gh_hosts_path(vars(&[("AppData", "/a")]), home.clone(), false),
            Some(
                PathBuf::from("/h")
                    .join(".config")
                    .join("gh")
                    .join("hosts.yml")
            )
        );
        assert_eq!(gh_hosts_path(vars(&[]), None, false), None);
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
                "number,title,state,isDraft,url,isCrossRepository,headRepositoryOwner",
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
    fn a_gh_spawn_failure_blocks_every_lookup_for_ten_minutes() {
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

    fn info(number: u64, state: PrState) -> PrInfo {
        PrInfo {
            url: pr_url(number),
            title: "t".to_string(),
            state,
        }
    }

    fn key(raw: &str) -> JiraKey {
        JiraKey::parse(raw).expect("key")
    }

    #[test]
    fn a_failing_list_for_one_branch_does_not_block_another_branch() {
        let start = Instant::now();
        let mut cache = ForkPrInfo::default();
        let a = list_key(Path::new("/w/a"), "feature/a");
        let b = list_key(Path::new("/w/a"), "feature/b");
        cache.note_list_failed(a.clone(), start);
        let gate = cache.list_gate(start + Duration::from_secs(599));
        assert!(!gate.global);
        assert!(gate.skip.contains(&a));
        assert!(!gate.skip.contains(&b));
        assert!(
            cache
                .list_gate(start + Duration::from_secs(600))
                .skip
                .is_empty()
        );
    }

    #[test]
    fn a_fresh_list_is_reused_until_five_minutes_pass() {
        let start = Instant::now();
        let mut cache = ForkPrInfo::default();
        let a = list_key(Path::new("/w/a"), "feature/a");
        cache.note_list_ok(a.clone(), vec![pr_url(1)], start);
        let gate = cache.list_gate(start + Duration::from_secs(299));
        assert_eq!(gate.fresh.get(&a), Some(&vec![pr_url(1)]));
        assert!(
            cache
                .list_gate(start + Duration::from_secs(300))
                .fresh
                .is_empty()
        );
    }

    #[test]
    fn a_failing_view_for_one_url_does_not_block_another_and_waits_ten_minutes() {
        let start = Instant::now();
        let mut cache = ForkPrInfo::default();
        let shown = [pr_url(1), pr_url(2)];
        cache.note_view_failure(&pr_url(1), start);
        assert!(!cache.backing_off(start));
        let later = start + Duration::from_secs(400);
        assert_eq!(cache.due(&shown, later), vec![pr_url(2)]);
        assert_eq!(cache.get(&pr_url(1)), None);
        let after = start + Duration::from_secs(600);
        assert_eq!(cache.due(&shown, after), shown.to_vec());
        cache.prune(after);
        assert!(cache.view_failed.is_empty());
    }

    #[test]
    fn a_failing_view_keeps_the_pull_request_details_already_known() {
        let start = Instant::now();
        let mut cache = ForkPrInfo::default();
        let known = info(1, PrState::Open);
        cache.store(&pr_url(1), Some(known.clone()), start);
        let failed = start + Duration::from_secs(300);
        cache.note_view_failure(&pr_url(1), failed);
        assert_eq!(cache.get(&pr_url(1)), Some(&known));
        assert!(!cache.is_stale(&pr_url(1), failed + Duration::from_secs(299)));
        assert_eq!(cache.view_failed.get(&pr_url(1).url()), Some(&failed));
        cache.note_view_failure(&pr_url(2), failed);
        assert_eq!(cache.get(&pr_url(2)), None);
        assert!(!cache.is_stale(&pr_url(2), failed));
    }

    #[test]
    fn the_view_pass_leaves_out_branch_prs_of_a_conversation_whose_follow_runs() {
        let mut links = ForkLinks::load(None);
        links
            .store_mut()
            .entry("a")
            .set_branch(vec![LinkValue::Pr(pr_url(1))]);
        links
            .store_mut()
            .entry("b")
            .set_branch(vec![LinkValue::Pr(pr_url(2))]);
        let shown = [pr_url(1), pr_url(2), pr_url(3)];
        assert_eq!(view_pass_urls(&links, &shown), shown.to_vec());
        assert!(links.begin_follow("a"));
        assert_eq!(view_pass_urls(&links, &shown), vec![pr_url(2), pr_url(3)]);
        links.finish_follow("a");
        assert_eq!(view_pass_urls(&links, &shown), shown.to_vec());
    }

    #[test]
    fn a_recent_list_feeds_a_returning_branch_and_a_new_conversation() {
        let recent = ListRead::Recent(vec![pr_url(7), pr_url(8)]);
        let wanted = vec![LinkValue::Pr(pr_url(7)), LinkValue::Pr(pr_url(8))];
        let back = branch_values(
            Some("feature/a"),
            &recent,
            &held(&[2]),
            &[],
            Some("feature/b"),
            |_| None,
        );
        assert_eq!(back.values, wanted);
        let fresh = branch_values(Some("feature/a"), &recent, &[], &[], None, |_| None);
        assert_eq!(fresh.values, wanted);
    }

    fn held(numbers: &[u64]) -> Vec<PrUrl> {
        numbers.iter().copied().map(pr_url).collect()
    }

    #[test]
    fn a_failed_or_skipped_list_keeps_the_previous_pull_requests() {
        for list in [ListRead::Failed, ListRead::Skipped] {
            for followed in [Some("feature/a"), None] {
                let out = branch_values(
                    Some("feature/a"),
                    &list,
                    &held(&[1, 2]),
                    &[],
                    followed,
                    |_| None,
                );
                assert_eq!(
                    out.values,
                    vec![LinkValue::Pr(pr_url(1)), LinkValue::Pr(pr_url(2))],
                    "{list:?} {followed:?}"
                );
            }
            let out = branch_values(
                Some("feature/b"),
                &list,
                &held(&[1]),
                &[],
                Some("feature/a"),
                |_| None,
            );
            assert!(out.values.is_empty());
        }
    }

    #[test]
    fn a_listed_set_replaces_the_branch_links_and_a_skip_clears_them() {
        let list = ListRead::Listed(vec![info(5, PrState::Open), info(6, PrState::Merged)]);
        let out = branch_values(
            Some("feature/b"),
            &list,
            &held(&[1]),
            &[],
            Some("feature/a"),
            |_| None,
        );
        assert_eq!(
            out.values,
            vec![LinkValue::Pr(pr_url(5)), LinkValue::Pr(pr_url(6))]
        );
        let out = branch_values(
            None,
            &list,
            &held(&[1]),
            &[key("CXM-1")],
            Some("feature/a"),
            |_| Some(true),
        );
        assert!(out.values.is_empty());
        assert_eq!(out.awaiting, None);
    }

    #[test]
    fn a_jira_key_in_the_branch_links_only_after_jira_confirms_it() {
        let list = ListRead::Listed(Vec::new());
        let branch = Some("feature/CXM-12-x");
        let out = branch_values(branch, &list, &[], &[], None, |_| Some(true));
        assert_eq!(out.values, vec![LinkValue::Jira(key("CXM-12"))]);
        let out = branch_values(branch, &list, &[], &[], None, |_| Some(false));
        assert!(out.values.is_empty() && out.awaiting.is_none());
        let out = branch_values(branch, &list, &[], &[], None, |_| None);
        assert!(out.values.is_empty());
        assert_eq!(out.awaiting, Some(key("CXM-12")));
        let out = branch_values(branch, &list, &[], &[key("CXM-12")], None, |_| None);
        assert_eq!(out.values, vec![LinkValue::Jira(key("CXM-12"))]);
        assert_eq!(out.awaiting, Some(key("CXM-12")));
    }

    #[test]
    fn remote_owner_reads_every_url_form() {
        for (url, owner) in [
            (
                "https://github.com/Creeperface01/paneflow.git",
                "creeperface01",
            ),
            ("https://user@github.com:443/Owner/repo", "owner"),
            ("ssh://git@github.com:22/Owner/repo.git", "owner"),
            ("git@github.com:Owner/repo.git", "owner"),
            ("git://github.com/Owner/repo", "owner"),
        ] {
            assert_eq!(remote_owner(url).as_deref(), Some(owner), "{url}");
        }
        for url in [
            "/srv/repo.git",
            "file:///srv/repo",
            "repo",
            "C:/repo",
            "C:\\repo",
        ] {
            assert_eq!(remote_owner(url), None, "{url}");
        }
    }

    fn owner_rows() -> serde_json::Value {
        serde_json::json!([
            {"number": 1, "isCrossRepository": true, "headRepositoryOwner": {"login": "jan"}},
            {"number": 2, "isCrossRepository": true, "headRepositoryOwner": {"login": "stranger"}},
            {"number": 3, "isCrossRepository": false, "headRepositoryOwner": {"login": "upstream"}}
        ])
    }

    fn numbers(rows: &serde_json::Value) -> Vec<i64> {
        rows.as_array()
            .expect("array")
            .iter()
            .filter_map(|row| row["number"].as_i64())
            .collect()
    }

    #[test]
    fn own_branch_rows_keeps_the_push_owners_rows() {
        assert_eq!(numbers(&own_branch_rows(&owner_rows(), Some("Jan"))), [1]);
        assert_eq!(numbers(&own_branch_rows(&owner_rows(), None)), [3]);
    }

    #[test]
    fn a_row_without_owner_fields_is_dropped() {
        let rows = serde_json::json!([{"number": 1}]);
        assert!(numbers(&own_branch_rows(&rows, Some("jan"))).is_empty());
        assert!(numbers(&own_branch_rows(&rows, None)).is_empty());
    }

    #[test]
    fn push_owner_follows_git_push_precedence() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = repo(&tmp);
        for (remote, owner) in [
            ("origin", "origin-owner"),
            ("upstream", "branch-remote-owner"),
            ("default", "push-default-owner"),
            ("fork", "push-remote-owner"),
        ] {
            run(
                &root,
                &[
                    "remote",
                    "add",
                    remote,
                    &format!("https://github.com/{owner}/r.git"),
                ],
            );
        }

        assert_eq!(push_owner(&root, "x").as_deref(), Some("origin-owner"));
        run(&root, &["config", "branch.x.remote", "upstream"]);
        assert_eq!(
            push_owner(&root, "x").as_deref(),
            Some("branch-remote-owner")
        );
        run(&root, &["config", "remote.pushDefault", "default"]);
        assert_eq!(
            push_owner(&root, "x").as_deref(),
            Some("push-default-owner")
        );
        run(&root, &["config", "branch.x.pushRemote", "fork"]);
        assert_eq!(push_owner(&root, "x").as_deref(), Some("push-remote-owner"));
        assert_eq!(
            push_owner(&root, "y").as_deref(),
            Some("push-default-owner")
        );
    }

    #[test]
    fn push_owner_without_a_remote_is_none() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = repo(&tmp);
        assert_eq!(push_owner(&root, "x"), None);

        run(
            &root,
            &["remote", "add", "upstream", "https://github.com/o/r.git"],
        );
        assert_eq!(push_owner(&root, "x"), None);
    }

    fn process_vars(
        pairs: &'static [(&'static str, &'static str)],
    ) -> impl Fn(&str) -> Option<OsString> {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    fn space_env_of(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn space_gh_hosts_are_trusted() {
        let home_hosts = PathBuf::from("/h")
            .join(".config")
            .join("gh")
            .join("hosts.yml");
        let work_hosts = PathBuf::from("/work/gh").join("hosts.yml");
        let files = HashMap::from([
            (
                home_hosts.clone(),
                "github.com:\n    user: me\nghe.home.example:\n".to_string(),
            ),
            (
                work_hosts.clone(),
                "ghe.work.example:\n    user: me\nghe.home.example:\n".to_string(),
            ),
        ]);
        let reads = std::cell::RefCell::new(Vec::new());
        let read = |path: &Path| {
            reads.borrow_mut().push(path.to_path_buf());
            files.get(path).cloned()
        };

        let process_only = gh_hosts_of_envs(
            &process_vars(&[("GH_HOST", "ghe.home.example")]),
            &[],
            Some(PathBuf::from("/h")),
            false,
            read,
        );
        assert_eq!(process_only, ["github.com", "ghe.home.example"]);

        reads.borrow_mut().clear();
        let spaces = [
            space_env_of(&[("GH_CONFIG_DIR", "/work/gh")]),
            space_env_of(&[("GIT_AUTHOR_NAME", "Me")]),
            space_env_of(&[("GH_HOST", "GHE.Space.example")]),
        ];
        let with_spaces = gh_hosts_of_envs(
            &process_vars(&[("GH_HOST", "ghe.home.example")]),
            &spaces,
            Some(PathBuf::from("/h")),
            false,
            read,
        );
        assert_eq!(
            with_spaces,
            [
                "github.com",
                "ghe.home.example",
                "ghe.work.example",
                "ghe.space.example"
            ]
        );
        assert_eq!(*reads.borrow(), [home_hosts, work_hosts]);
    }

    #[test]
    fn a_non_file_hosts_path_counts_as_no_hosts() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("hosts.yml");
        std::fs::create_dir(&dir).expect("hosts.yml directory");

        assert_eq!(read_gh_hosts_file(&dir), None);
        assert_eq!(read_gh_hosts_file(&tmp.path().join("missing.yml")), None);
    }

    #[test]
    fn a_cut_inside_a_character_keeps_the_hosts_before_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("hosts.yml");
        let head = "github.com:\nghe.corp.example:\n# ";
        let cap = usize::try_from(GH_HOSTS_READ_CAP).expect("cap fits usize");
        let mut text = head.to_string();
        text.push_str(&"x".repeat(cap - 1 - head.len()));
        text.push('\u{20ac}');
        text.push_str("\nghe.after.example:\n");
        std::fs::write(&path, &text).expect("write hosts.yml");

        let read = read_gh_hosts_file(&path).expect("hosts read");

        assert!(read.len() < text.len());
        assert_eq!(gh_config_hosts(&read), ["github.com", "ghe.corp.example"]);
    }
}
