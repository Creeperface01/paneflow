use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity};
use paneflow_fork::JiraKey;
use paneflow_fork::jira::{
    self, CachedDetail, DEFAULT_FIRST_MESSAGE, DEFAULT_JQL, JiraCache, JiraIssue, JiraSettings,
    TOKEN_ENV, jira_cache_path_in, jira_settings_path_in, normalize_email, normalize_site,
};

use crate::PaneFlowApp;
use crate::app::fork_resume::{FileSnapshot, WriteOrder, read_fork_file};
use crate::widgets::text_input::TextInput;

const JIRA_TIMEOUT: Duration = Duration::from_secs(15);
const JIRA_FIELDS: &str = "summary,status,priority";
const SEARCH_MAX_RESULTS: &str = "50";

pub(crate) const SITE_PLACEHOLDER: &str = "https://your-site.atlassian.net";
pub(crate) const INVALID_SITE: &str = "Enter an https:// Jira site.";
pub(crate) const INVALID_EMAIL: &str = "Enter the email of your Atlassian account.";
pub(crate) const TOKEN_NOT_SAVED: &str = "Couldn't save the token in the system keychain.";
pub(crate) const TOKEN_NOT_REMOVED: &str = "Couldn't remove the token from the system keychain.";

#[derive(Clone)]
pub(crate) struct Secret(String);

impl Secret {
    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct JiraConn {
    pub site: String,
    pub email: String,
    token: Secret,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JiraError {
    Unauthorized,
    Status(u16),
    Network(String),
    Parse,
}

impl fmt::Display for JiraError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JiraError::Unauthorized => {
                f.write_str("Jira refused the API token. Replace it in Settings > Jira.")
            }
            JiraError::Status(code) => write!(f, "Jira answered HTTP {code}."),
            JiraError::Network(kind) => write!(f, "Couldn't reach Jira: {kind}."),
            JiraError::Parse => f.write_str("Jira sent an answer PaneFlow couldn't read."),
        }
    }
}

pub(crate) fn jira_search(
    base: &str,
    conn: &JiraConn,
    jql: &str,
) -> Result<Vec<JiraIssue>, JiraError> {
    let url = format!("{base}/rest/api/3/search/jql");
    let response = jira_get(&url, conn)
        .query("jql", jql)
        .query("fields", JIRA_FIELDS)
        .query("maxResults", SEARCH_MAX_RESULTS)
        .call();
    let body = read_body(response)?;
    if !body.get("issues").is_some_and(serde_json::Value::is_array) {
        return Err(JiraError::Parse);
    }
    Ok(jira::parse_search(&body))
}

pub(crate) fn jira_issue(
    base: &str,
    conn: &JiraConn,
    key: &JiraKey,
) -> Result<Option<JiraIssue>, JiraError> {
    let url = format!("{base}/rest/api/3/issue/{}", key.as_str());
    let response = jira_get(&url, conn).query("fields", JIRA_FIELDS).call();
    match read_body(response) {
        Ok(body) => jira::parse_issue(&body).map(Some).ok_or(JiraError::Parse),
        Err(JiraError::Status(404)) => Ok(None),
        Err(error) => Err(error),
    }
}

fn jira_get(url: &str, conn: &JiraConn) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    ureq::get(url)
        .config()
        .timeout_global(Some(JIRA_TIMEOUT))
        .max_redirects(0)
        .build()
        .header(
            "Authorization",
            &jira::basic_auth(&conn.email, conn.token.expose()),
        )
        .header("Accept", "application/json")
        .header(
            "User-Agent",
            &format!("paneflow-fork/{}", env!("CARGO_PKG_VERSION")),
        )
}

fn read_body(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<serde_json::Value, JiraError> {
    let mut response = response.map_err(request_error)?;
    let status = response.status();
    if !status.is_success() {
        return Err(JiraError::Status(status.as_u16()));
    }
    response
        .body_mut()
        .read_json::<serde_json::Value>()
        .map_err(|_| JiraError::Parse)
}

fn request_error(error: ureq::Error) -> JiraError {
    let kind = match error {
        ureq::Error::StatusCode(401 | 403) => return JiraError::Unauthorized,
        ureq::Error::StatusCode(code) => return JiraError::Status(code),
        ureq::Error::Timeout(_) => "the request timed out".to_string(),
        ureq::Error::HostNotFound => "the host was not found".to_string(),
        ureq::Error::ConnectionFailed => "the connection failed".to_string(),
        ureq::Error::Io(io) => io.kind().to_string(),
        ureq::Error::Tls(_) => "the secure connection failed".to_string(),
        _ => "the request failed".to_string(),
    };
    JiraError::Network(kind)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenSource {
    None,
    Keychain,
    Env,
}

pub(crate) struct ForkJira {
    pub(crate) settings: JiraSettings,
    settings_path: Option<PathBuf>,
    settings_order: Arc<WriteOrder>,
    pub(crate) cache_path: Option<PathBuf>,
    cache_order: Arc<WriteOrder>,
    inflight: HashSet<String>,
    detail_failed_at: HashMap<String, u64>,
    pub(crate) paused_until: Option<u64>,
    pub(crate) conn: Option<JiraConn>,
    pub(crate) token_source: TokenSource,
    env_token: Option<Secret>,
    token_epoch: u64,
    pub(crate) cache: JiraCache,
    #[allow(dead_code, reason = "the Jira rail shows it from Task 9")]
    pub(crate) last_error: Option<String>,
    pub(crate) site_input: Entity<TextInput>,
    pub(crate) email_input: Entity<TextInput>,
    pub(crate) token_input: Entity<TextInput>,
    pub(crate) jql_input: Entity<TextInput>,
    pub(crate) first_message_input: Entity<TextInput>,
    pub(crate) settings_notice: Option<String>,
    pub(crate) notice_is_error: bool,
    pub(crate) replacing_token: bool,
    pub(crate) testing: bool,
}

impl ForkJira {
    pub(crate) fn load(home: Option<&Path>, cx: &mut Context<PaneFlowApp>) -> Self {
        let settings_path = home.map(jira_settings_path_in);
        let cache_path = home.map(jira_cache_path_in);
        let settings = settings_path
            .as_deref()
            .and_then(read_fork_file)
            .map(|text| JiraSettings::decode(&text))
            .unwrap_or_default();
        let cache = cache_path
            .as_deref()
            .and_then(read_fork_file)
            .map(|text| JiraCache::decode(&text))
            .unwrap_or_default();
        let site_input = field(&settings.site, SITE_PLACEHOLDER, "Jira site", cx);
        let email_input = field(&settings.email, "name@company.com", "Jira email", cx);
        let token_input = field("", "Paste the API token", "Jira API token", cx);
        let jql_input = field(&settings.jql, DEFAULT_JQL, "Jira issue filter", cx);
        let first_message_input = field(
            &settings.first_message,
            DEFAULT_FIRST_MESSAGE,
            "First message",
            cx,
        );
        let mut jira = Self {
            settings,
            settings_path,
            settings_order: Arc::default(),
            cache_path,
            cache_order: Arc::default(),
            inflight: HashSet::new(),
            detail_failed_at: HashMap::new(),
            paused_until: None,
            conn: None,
            token_source: TokenSource::None,
            env_token: env_token(),
            token_epoch: 0,
            cache,
            last_error: None,
            site_input,
            email_input,
            token_input,
            jql_input,
            first_message_input,
            settings_notice: None,
            notice_is_error: false,
            replacing_token: false,
            testing: false,
        };
        jira.begin_token_read(cx);
        jira
    }

    fn begin_token_read(&mut self, cx: &mut Context<PaneFlowApp>) {
        self.token_epoch += 1;
        if let Some(token) = self.env_token.clone() {
            self.connect(Some(token), TokenSource::Env);
            return;
        }
        self.connect(None, TokenSource::None);
        let Some(site) = self.settings.valid_site() else {
            return;
        };
        let epoch = self.token_epoch;
        let read = cx.read_credentials(site);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |app, cx| {
                if app.fork_jira.token_epoch != epoch {
                    return;
                }
                match result {
                    Ok(found) => app.fork_jira.adopt_stored(found),
                    Err(error) => log::warn!("paneflow-fork: cannot read the Jira token: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn adopt_stored(&mut self, found: Option<(String, Vec<u8>)>) {
        let token =
            found.and_then(|(account, bytes)| stored_token(&account, bytes, &self.settings.email));
        self.connect(token, TokenSource::Keychain);
    }

    fn connect(&mut self, token: Option<Secret>, source: TokenSource) {
        self.token_source = if token.is_some() {
            source
        } else {
            TokenSource::None
        };
        self.conn = token
            .filter(|_| self.settings.is_connected_shape())
            .map(|token| JiraConn {
                site: self.settings.site.clone(),
                email: self.settings.email.clone(),
                token,
            });
    }

    fn set_notice(&mut self, text: impl Into<String>, is_error: bool) {
        self.settings_notice = Some(text.into());
        self.notice_is_error = is_error;
    }

    fn clear_notice(&mut self) {
        self.settings_notice = None;
        self.notice_is_error = false;
    }

    fn settings_snapshot(&self) -> Option<FileSnapshot> {
        let path = self.settings_path.clone()?;
        Some(FileSnapshot::issue(
            path,
            self.settings.encode(),
            &self.settings_order,
        ))
    }

    fn typed_settings(&self, cx: &App) -> Result<JiraSettings, &'static str> {
        settings_from_inputs(
            &self.site_input.read(cx).value(),
            &self.email_input.read(cx).value(),
            &self.jql_input.read(cx).value(),
            &self.first_message_input.read(cx).value(),
        )
    }

    fn show_settings(&self, cx: &mut Context<PaneFlowApp>) {
        for (input, value) in [
            (&self.site_input, &self.settings.site),
            (&self.email_input, &self.settings.email),
            (&self.jql_input, &self.settings.jql),
            (&self.first_message_input, &self.settings.first_message),
        ] {
            if input.read(cx).value() != *value {
                let value = value.clone();
                input.update(cx, |input, cx| input.set_value(value, cx));
            }
        }
    }
}

fn field(
    initial: &str,
    placeholder: &'static str,
    name: &'static str,
    cx: &mut Context<PaneFlowApp>,
) -> Entity<TextInput> {
    let initial = initial.to_string();
    cx.new(|cx| TextInput::new(initial, placeholder, cx).with_accessible_name(name))
}

fn env_token() -> Option<Secret> {
    let value = std::env::var(TOKEN_ENV).ok()?;
    let token = value.trim();
    (!token.is_empty()).then(|| Secret(token.to_string()))
}

fn stored_token(account: &str, bytes: Vec<u8>, email: &str) -> Option<Secret> {
    if !account.eq_ignore_ascii_case(email) {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let token = text.trim();
    (!token.is_empty()).then(|| Secret(token.to_string()))
}

fn settings_from_inputs(
    site: &str,
    email: &str,
    jql: &str,
    first_message: &str,
) -> Result<JiraSettings, &'static str> {
    let site = normalize_site(site).ok_or(INVALID_SITE)?;
    let email = normalize_email(email).ok_or(INVALID_EMAIL)?;
    let or_default = |typed: &str, default: &str| {
        let typed = typed.trim();
        if typed.is_empty() { default } else { typed }.to_string()
    };
    Ok(JiraSettings {
        site,
        email,
        jql: or_default(jql, DEFAULT_JQL),
        first_message: or_default(first_message, DEFAULT_FIRST_MESSAGE),
    })
}

impl PaneFlowApp {
    pub(crate) fn fork_jira_connected(&self) -> bool {
        self.fork_jira.conn.is_some()
    }

    pub(crate) fn fork_jira_browse_url(&self, key: &JiraKey) -> Option<String> {
        self.fork_jira
            .settings
            .valid_site()
            .map(|site| jira::browse_url(site, key))
    }

    pub(crate) fn fork_jira_save_settings(&mut self, cx: &mut Context<Self>) {
        self.fork_jira.paused_until = None;
        self.fork_jira.clear_notice();
        if self.fork_jira_commit_inputs(cx) == Some(true) {
            self.fork_jira.begin_token_read(cx);
        }
        cx.notify();
    }

    pub(crate) fn fork_jira_save_token(&mut self, cx: &mut Context<Self>) {
        if self.fork_jira.token_source == TokenSource::Env {
            return;
        }
        let typed = self.fork_jira.token_input.read(cx).value();
        let token = typed.trim();
        if token.is_empty() {
            return;
        }
        let token = Secret(token.to_string());
        self.fork_jira.paused_until = None;
        self.fork_jira.clear_notice();
        let Some(account_changed) = self.fork_jira_commit_inputs(cx) else {
            cx.notify();
            return;
        };
        self.fork_jira.token_epoch += 1;
        if account_changed {
            self.fork_jira.connect(None, TokenSource::None);
        }
        let epoch = self.fork_jira.token_epoch;
        let write = cx.write_credentials(
            &self.fork_jira.settings.site,
            &self.fork_jira.settings.email,
            token.expose().as_bytes(),
        );
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        app.fork_jira
                            .token_input
                            .update(cx, |input, cx| input.clear(cx));
                        app.fork_jira.replacing_token = false;
                        if app.fork_jira.token_epoch == epoch {
                            app.fork_jira.connect(Some(token), TokenSource::Keychain);
                        }
                    }
                    Err(error) => {
                        log::warn!("paneflow-fork: cannot save the Jira token: {error}");
                        app.fork_jira.set_notice(TOKEN_NOT_SAVED, true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn fork_jira_replace_token(&mut self, cx: &mut Context<Self>) {
        self.fork_jira.replacing_token = true;
        cx.notify();
    }

    pub(crate) fn fork_jira_keep_token(&mut self, cx: &mut Context<Self>) {
        self.fork_jira.replacing_token = false;
        self.fork_jira
            .token_input
            .update(cx, |input, cx| input.clear(cx));
        cx.notify();
    }

    pub(crate) fn fork_jira_remove_token(&mut self, cx: &mut Context<Self>) {
        if self.fork_jira.token_source != TokenSource::Keychain {
            return;
        }
        self.fork_jira.clear_notice();
        self.fork_jira.token_epoch += 1;
        let epoch = self.fork_jira.token_epoch;
        let delete = cx.delete_credentials(&self.fork_jira.settings.site);
        cx.spawn(async move |this, cx| {
            let result = delete.await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        app.fork_jira.replacing_token = false;
                        if app.fork_jira.token_epoch == epoch {
                            app.fork_jira.connect(None, TokenSource::None);
                        }
                    }
                    Err(error) => {
                        log::warn!("paneflow-fork: cannot remove the Jira token: {error}");
                        app.fork_jira.set_notice(TOKEN_NOT_REMOVED, true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn fork_jira_test_connection(&mut self, cx: &mut Context<Self>) {
        if self.fork_jira.testing {
            return;
        }
        let Some(conn) = self.fork_jira.conn.clone() else {
            return;
        };
        let jql = self.fork_jira.settings.jql.clone();
        self.fork_jira.testing = true;
        self.fork_jira.clear_notice();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || jira_search(&conn.site, &conn, &jql)).await;
            let _ = this.update(cx, |app, cx| {
                app.fork_jira.testing = false;
                match result {
                    Ok(issues) => app
                        .fork_jira
                        .set_notice(format!("Connected: {} issues match.", issues.len()), false),
                    Err(error) => app.fork_jira.set_notice(error.to_string(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn fork_jira_detail(&self, key: &JiraKey) -> Option<&JiraIssue> {
        self.fork_jira
            .cache
            .details
            .get(key.as_str())
            .and_then(|detail| detail.issue.as_ref())
    }

    #[allow(
        dead_code,
        reason = "Task 8 asks whether a key is real before it links it"
    )]
    pub(crate) fn fork_jira_confirmed(
        &mut self,
        key: &JiraKey,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let lookup = detail_lookup(
            self.fork_jira.conn.is_some(),
            &self.fork_jira.cache,
            key.as_str(),
            unix_now(),
            &self.fork_jira.inflight,
            self.fork_jira.paused_until,
            &self.fork_jira.detail_failed_at,
        );
        match lookup {
            DetailLookup::Known(answer) => Some(answer),
            DetailLookup::Fetch => {
                self.fork_jira_fetch(key, cx);
                None
            }
            DetailLookup::Pending => None,
        }
    }

    pub(crate) fn fork_refresh_links(&mut self, cx: &mut Context<Self>) {
        if self.fork_jira.conn.is_none() {
            return;
        }
        let mut keys: Vec<JiraKey> = Vec::new();
        for ws in &self.workspaces {
            for tab in ws.tabs() {
                for key in self.fork_tab_links(ws, tab, cx).jira {
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
        }
        let now = unix_now();
        let live: HashSet<String> = keys.iter().map(|key| key.as_str().to_string()).collect();
        let before = self.fork_jira.cache.details.len();
        prune_details(
            &mut self.fork_jira.cache,
            &mut self.fork_jira.detail_failed_at,
            &live,
            now,
        );
        if self.fork_jira.cache.details.len() != before {
            self.fork_jira_persist_cache(cx);
        }
        let names: Vec<String> = keys.iter().map(|key| key.as_str().to_string()).collect();
        let due = due_keys(
            &self.fork_jira.cache,
            &names,
            now,
            &self.fork_jira.inflight,
            self.fork_jira.paused_until,
            &self.fork_jira.detail_failed_at,
        );
        for key in keys
            .iter()
            .filter(|key| due.iter().any(|name| name == key.as_str()))
        {
            self.fork_jira_fetch(key, cx);
        }
    }

    #[allow(
        dead_code,
        reason = "the forced refresh of the Jira rail calls it from Task 9"
    )]
    pub(crate) fn fork_jira_clear_pause(&mut self) {
        self.fork_jira.paused_until = None;
    }

    pub(crate) fn fork_jira_detail_arrived(&mut self, _key: &JiraKey, cx: &mut Context<Self>) {
        self.fork_jira_persist_cache(cx);
        cx.notify();
    }

    fn fork_jira_fetch(&mut self, key: &JiraKey, cx: &mut Context<Self>) {
        let Some(conn) = self.fork_jira.conn.clone() else {
            return;
        };
        let now = unix_now();
        if !detail_needs_fetch(
            &self.fork_jira.cache,
            key.as_str(),
            now,
            &self.fork_jira.inflight,
            self.fork_jira.paused_until,
            &self.fork_jira.detail_failed_at,
        ) {
            return;
        }
        self.fork_jira.inflight.insert(key.as_str().to_string());
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let asked = key.clone();
            let result = smol::unblock(move || jira_issue(&conn.site, &conn, &asked)).await;
            let _ = this.update(cx, |app, cx| {
                app.fork_jira.inflight.remove(key.as_str());
                let now = unix_now();
                match result {
                    Ok(issue) => {
                        app.fork_jira.last_error = None;
                        app.fork_jira.detail_failed_at.remove(key.as_str());
                        app.fork_jira
                            .cache
                            .details
                            .insert(key.as_str().to_string(), CachedDetail { at: now, issue });
                        app.fork_jira_detail_arrived(&key, cx);
                    }
                    Err(error) => {
                        app.fork_jira
                            .detail_failed_at
                            .insert(key.as_str().to_string(), now);
                        if let Some(until) = pause_until_after(&error, now) {
                            app.fork_jira.paused_until = Some(until);
                        }
                        app.fork_jira.last_error = Some(error.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn fork_jira_persist_cache(&self, cx: &mut Context<Self>) {
        let Some(path) = self.fork_jira.cache_path.clone() else {
            return;
        };
        let snapshot = FileSnapshot::issue(
            path,
            self.fork_jira.cache.encode(),
            &self.fork_jira.cache_order,
        );
        cx.background_spawn(smol::unblock(move || {
            if let Err(error) = snapshot.write() {
                log::warn!("paneflow-fork: cannot write the Jira cache: {error}");
            }
        }))
        .detach();
    }

    fn fork_jira_commit_inputs(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        let settings = match self.fork_jira.typed_settings(cx) {
            Ok(settings) => settings,
            Err(problem) => {
                self.fork_jira.set_notice(problem, true);
                return None;
            }
        };
        let account_changed = settings.site != self.fork_jira.settings.site
            || settings.email != self.fork_jira.settings.email;
        if settings != self.fork_jira.settings {
            self.fork_jira.settings = settings;
            self.fork_jira_persist_settings(cx);
        }
        self.fork_jira.show_settings(cx);
        Some(account_changed)
    }

    fn fork_jira_persist_settings(&self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.fork_jira.settings_snapshot() else {
            return;
        };
        cx.background_spawn(smol::unblock(move || {
            if let Err(error) = snapshot.write() {
                log::warn!("paneflow-fork: cannot write the Jira settings: {error}");
            }
        }))
        .detach();
    }
}

const DETAIL_FRESH_SECS: u64 = 300;
const PAUSE_SECS: u64 = 300;
const DETAIL_FETCHES_PER_TICK: usize = 4;
const DETAIL_KEEP_SECS: u64 = 7 * 24 * 60 * 60;

#[allow(
    dead_code,
    reason = "fork_jira_confirmed, used from Task 8, is its caller"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetailLookup {
    Known(bool),
    Fetch,
    Pending,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn confirmed(cache: &JiraCache, key: &str, now: u64) -> Option<bool> {
    let detail = cache.details.get(key)?;
    (now.saturating_sub(detail.at) < DETAIL_FRESH_SECS).then_some(detail.issue.is_some())
}

fn detail_needs_fetch(
    cache: &JiraCache,
    key: &str,
    now: u64,
    inflight: &HashSet<String>,
    paused_until: Option<u64>,
    failed_at: &HashMap<String, u64>,
) -> bool {
    if paused_until.is_some_and(|until| now < until) {
        return false;
    }
    if failed_at
        .get(key)
        .is_some_and(|at| now.saturating_sub(*at) < PAUSE_SECS)
    {
        return false;
    }
    !inflight.contains(key) && confirmed(cache, key, now).is_none()
}

#[allow(
    dead_code,
    reason = "fork_jira_confirmed, used from Task 8, is its caller"
)]
fn detail_lookup(
    connected: bool,
    cache: &JiraCache,
    key: &str,
    now: u64,
    inflight: &HashSet<String>,
    paused_until: Option<u64>,
    failed_at: &HashMap<String, u64>,
) -> DetailLookup {
    if !connected {
        return DetailLookup::Known(false);
    }
    if let Some(answer) = confirmed(cache, key, now) {
        return DetailLookup::Known(answer);
    }
    if detail_needs_fetch(cache, key, now, inflight, paused_until, failed_at) {
        DetailLookup::Fetch
    } else {
        DetailLookup::Pending
    }
}

fn pause_until_after(error: &JiraError, now: u64) -> Option<u64> {
    matches!(
        error,
        JiraError::Unauthorized | JiraError::Network(_) | JiraError::Status(429 | 500..=599)
    )
    .then_some(now + PAUSE_SECS)
}

fn due_keys(
    cache: &JiraCache,
    keys: &[String],
    now: u64,
    inflight: &HashSet<String>,
    paused_until: Option<u64>,
    failed_at: &HashMap<String, u64>,
) -> Vec<String> {
    keys.iter()
        .filter(|key| detail_needs_fetch(cache, key, now, inflight, paused_until, failed_at))
        .take(DETAIL_FETCHES_PER_TICK)
        .cloned()
        .collect()
}

fn prune_details(
    cache: &mut JiraCache,
    failed_at: &mut HashMap<String, u64>,
    live: &HashSet<String>,
    now: u64,
) {
    cache.details.retain(|key, detail| {
        live.contains(key) || now.saturating_sub(detail.at) < DETAIL_KEEP_SECS
    });
    failed_at.retain(|_, at| now.saturating_sub(*at) < PAUSE_SECS);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};

    const TOKEN: &str = "tok-SECRET-41f2";

    struct Seen {
        line: String,
        headers: Vec<(String, String)>,
    }

    impl Seen {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }
    }

    fn serve_once(status: &'static str, body: String) -> (String, Receiver<Seen>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let (sent, seen) = channel();
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                return;
            }
            let mut headers = Vec::new();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header == "\r\n" || header.is_empty() {
                    break;
                }
                if let Some((name, value)) = header.trim_end().split_once(':') {
                    headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
                }
            }
            let mut stream = stream;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = sent.send(Seen {
                line: line.trim_end().to_string(),
                headers,
            });
        });
        (base, seen)
    }

    fn conn(site: &str) -> JiraConn {
        JiraConn {
            site: site.to_string(),
            email: "a@b.c".to_string(),
            token: Secret(TOKEN.to_string()),
        }
    }

    fn seen(rx: &Receiver<Seen>) -> Seen {
        rx.recv_timeout(Duration::from_secs(30)).expect("request")
    }

    #[test]
    fn invalid_jira_settings_save_nothing_and_blanks_take_the_defaults() {
        assert_eq!(
            settings_from_inputs("http://x.atlassian.net", "a@b.c", "", ""),
            Err(INVALID_SITE)
        );
        assert_eq!(
            settings_from_inputs("https://x.atlassian.net", "nobody", "", ""),
            Err(INVALID_EMAIL)
        );
        let saved = settings_from_inputs(
            " https://X.atlassian.net/jira/your-work ",
            " a@b.c ",
            "  ",
            "",
        )
        .expect("valid");
        assert_eq!(saved.site, "https://x.atlassian.net");
        assert_eq!(saved.email, "a@b.c");
        assert_eq!(saved.jql, DEFAULT_JQL);
        assert_eq!(saved.first_message, DEFAULT_FIRST_MESSAGE);
        assert!(saved.is_connected_shape());
        let custom = settings_from_inputs(
            "https://x.atlassian.net",
            "a@b.c",
            " project = X ",
            "Go {key}",
        )
        .expect("valid");
        assert_eq!(custom.jql, "project = X");
        assert_eq!(custom.first_message, "Go {key}");
    }

    #[test]
    fn a_stored_jira_token_is_used_only_with_its_account() {
        let found = stored_token("A@B.c", b" tok \n".to_vec(), "a@b.c").expect("token");
        assert_eq!(found.expose(), "tok");
        assert_eq!(format!("{found:?}"), "Secret(..)");
        assert!(stored_token("other@b.c", b"tok".to_vec(), "a@b.c").is_none());
        assert!(stored_token("a@b.c", b"   ".to_vec(), "a@b.c").is_none());
        assert!(stored_token("a@b.c", vec![0xff, 0xfe], "a@b.c").is_none());
    }

    #[test]
    fn the_search_sends_basic_auth_and_the_jql() {
        let body = serde_json::json!({
            "issues": [
                {"key": "CXMDEV-1702", "fields": {
                    "summary": "Fix the deploy",
                    "status": {"name": "In Progress", "statusCategory": {"key": "indeterminate"}},
                    "priority": {"name": "High"}
                }}
            ],
            "isLast": true
        })
        .to_string();
        let (base, rx) = serve_once("200 OK", body);
        let issues = jira_search(&base, &conn(&base), "project = CXMDEV").expect("search");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].key.as_str(), "CXMDEV-1702");
        let request = seen(&rx);
        assert_eq!(
            request.line,
            "GET /rest/api/3/search/jql?jql=project%20%3D%20CXMDEV&fields=summary%2Cstatus%2Cpriority&maxResults=50 HTTP/1.1"
        );
        assert_eq!(
            request.header("authorization"),
            Some(jira::basic_auth("a@b.c", TOKEN).as_str())
        );
        assert_eq!(request.header("accept"), Some("application/json"));
        assert_eq!(
            request.header("user-agent"),
            Some(format!("paneflow-fork/{}", env!("CARGO_PKG_VERSION")).as_str())
        );
    }

    #[test]
    fn a_401_is_unauthorized_and_never_echoes_the_token() {
        for status in ["401 Unauthorized", "403 Forbidden"] {
            let echo = format!(r#"{{"errorMessages":["bad token {TOKEN}"]}}"#);
            let (base, rx) = serve_once(status, echo);
            let connection = conn(&base);
            let error = jira_search(&base, &connection, DEFAULT_JQL).expect_err("refused");
            seen(&rx);
            assert_eq!(error, JiraError::Unauthorized, "{status}");
            for shown in [
                error.to_string(),
                format!("{error:?}"),
                format!("{connection:?}"),
            ] {
                assert!(!shown.contains(TOKEN), "{shown}");
            }
            assert!(format!("{connection:?}").contains("Secret(..)"));
        }
        let (base, rx) = serve_once("500 Internal Server Error", String::new());
        let error = jira_search(&base, &conn(&base), DEFAULT_JQL).expect_err("500");
        seen(&rx);
        assert_eq!(error.to_string(), "Jira answered HTTP 500.");
        let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", closed.local_addr().expect("addr"));
        drop(closed);
        let error = jira_search(&base, &conn(&base), DEFAULT_JQL).expect_err("closed");
        assert!(matches!(error, JiraError::Network(_)), "{error:?}");
        assert!(!error.to_string().contains(TOKEN));
    }

    #[test]
    fn a_missing_issue_is_none() {
        let (base, rx) = serve_once("404 Not Found", r#"{"errorMessages":[]}"#.to_string());
        let key = JiraKey::parse("CXMDEV-9").expect("key");
        assert_eq!(jira_issue(&base, &conn(&base), &key), Ok(None));
        assert_eq!(
            seen(&rx).line,
            "GET /rest/api/3/issue/CXMDEV-9?fields=summary%2Cstatus%2Cpriority HTTP/1.1"
        );
        let body = serde_json::json!({"key": "CXMDEV-9", "fields": {
            "summary": "Nine",
            "status": {"name": "Done", "statusCategory": {"key": "done"}}
        }})
        .to_string();
        let (base, rx) = serve_once("200 OK", body);
        let found = jira_issue(&base, &conn(&base), &key).expect("issue");
        seen(&rx);
        assert_eq!(found.map(|issue| issue.summary).as_deref(), Some("Nine"));
        let (base, rx) = serve_once("200 OK", "not json".to_string());
        assert_eq!(jira_issue(&base, &conn(&base), &key), Err(JiraError::Parse));
        seen(&rx);
    }

    fn nofail() -> HashMap<String, u64> {
        HashMap::new()
    }

    fn issue(raw: &str) -> JiraIssue {
        JiraIssue {
            key: JiraKey::parse(raw).expect("key"),
            summary: "Fix it".to_string(),
            status: "In Progress".to_string(),
            category: paneflow_fork::jira::StatusCategory::InProgress,
            priority: None,
        }
    }

    fn cache_with(key: &str, at: u64, found: bool) -> JiraCache {
        let mut cache = JiraCache::default();
        cache.details.insert(
            key.to_string(),
            CachedDetail {
                at,
                issue: found.then(|| issue(key)),
            },
        );
        cache
    }

    #[test]
    fn a_fresh_detail_answers_without_a_fetch() {
        let none = HashSet::new();
        let found = cache_with("CXM-1", 1_000, true);
        let missing = cache_with("CXM-1", 1_000, false);
        assert_eq!(confirmed(&found, "CXM-1", 1_299), Some(true));
        assert_eq!(confirmed(&missing, "CXM-1", 1_299), Some(false));
        assert!(!detail_needs_fetch(
            &found,
            "CXM-1",
            1_299,
            &none,
            None,
            &nofail()
        ));
        assert_eq!(
            detail_lookup(true, &found, "CXM-1", 1_299, &none, None, &nofail()),
            DetailLookup::Known(true)
        );
    }

    #[test]
    fn a_stale_or_missing_detail_schedules_one_fetch() {
        let mut inflight = HashSet::new();
        let stale = cache_with("CXM-1", 1_000, true);
        assert_eq!(confirmed(&stale, "CXM-1", 1_300), None);
        assert!(detail_needs_fetch(
            &stale,
            "CXM-1",
            1_300,
            &inflight,
            None,
            &nofail()
        ));
        assert!(detail_needs_fetch(
            &JiraCache::default(),
            "CXM-2",
            1_300,
            &inflight,
            None,
            &nofail()
        ));
        assert_eq!(
            detail_lookup(true, &stale, "CXM-1", 1_300, &inflight, None, &nofail()),
            DetailLookup::Fetch
        );
        inflight.insert("CXM-1".to_string());
        assert!(!detail_needs_fetch(
            &stale,
            "CXM-1",
            1_300,
            &inflight,
            None,
            &nofail()
        ));
        assert_eq!(
            detail_lookup(true, &stale, "CXM-1", 1_300, &inflight, None, &nofail()),
            DetailLookup::Pending
        );
    }

    #[test]
    fn without_a_connection_nothing_is_fetched_and_keys_are_unconfirmed() {
        let none = HashSet::new();
        assert_eq!(
            detail_lookup(
                false,
                &JiraCache::default(),
                "CXM-1",
                1_300,
                &none,
                None,
                &nofail()
            ),
            DetailLookup::Known(false)
        );
        let found = cache_with("CXM-1", 1_000, true);
        assert_eq!(
            detail_lookup(false, &found, "CXM-1", 1_100, &none, None, &nofail()),
            DetailLookup::Known(false)
        );
    }

    #[test]
    fn a_refused_token_pauses_every_jira_request_for_five_minutes() {
        let none = HashSet::new();
        let empty = JiraCache::default();
        assert_eq!(
            pause_until_after(&JiraError::Unauthorized, 1_000),
            Some(1_300)
        );
        assert_eq!(
            pause_until_after(&JiraError::Network("timed out".to_string()), 1_000),
            Some(1_300)
        );
        assert_eq!(pause_until_after(&JiraError::Status(404), 1_000), None);
        assert_eq!(pause_until_after(&JiraError::Parse, 1_000), None);
        assert!(!detail_needs_fetch(
            &empty,
            "CXM-1",
            1_299,
            &none,
            Some(1_300),
            &nofail()
        ));
        assert_eq!(
            detail_lookup(true, &empty, "CXM-1", 1_299, &none, Some(1_300), &nofail()),
            DetailLookup::Pending
        );
        assert!(detail_needs_fetch(
            &empty,
            "CXM-1",
            1_300,
            &none,
            Some(1_300),
            &nofail()
        ));
    }

    #[test]
    fn a_server_outage_or_throttle_pauses_but_a_missing_issue_does_not() {
        assert_eq!(
            pause_until_after(&JiraError::Status(429), 1_000),
            Some(1_300)
        );
        assert_eq!(
            pause_until_after(&JiraError::Status(500), 1_000),
            Some(1_300)
        );
        assert_eq!(
            pause_until_after(&JiraError::Status(503), 1_000),
            Some(1_300)
        );
        assert_eq!(pause_until_after(&JiraError::Status(404), 1_000), None);
        assert_eq!(pause_until_after(&JiraError::Status(400), 1_000), None);
    }

    #[test]
    fn a_failed_key_waits_five_minutes_before_another_request() {
        let none = HashSet::new();
        let empty = JiraCache::default();
        let failed = HashMap::from([("CXM-1".to_string(), 1_000)]);
        assert!(!detail_needs_fetch(
            &empty, "CXM-1", 1_299, &none, None, &failed
        ));
        assert!(detail_needs_fetch(
            &empty, "CXM-1", 1_300, &none, None, &failed
        ));
        assert!(detail_needs_fetch(
            &empty, "CXM-2", 1_299, &none, None, &failed
        ));
        assert_eq!(
            detail_lookup(true, &empty, "CXM-1", 1_299, &none, None, &failed),
            DetailLookup::Pending
        );
    }

    #[test]
    fn a_tick_starts_at_most_four_detail_fetches() {
        let none = HashSet::new();
        let keys: Vec<String> = (1..=9).map(|n| format!("CXM-{n}")).collect();
        let due = due_keys(&JiraCache::default(), &keys, 1_000, &none, None, &nofail());
        assert_eq!(due, ["CXM-1", "CXM-2", "CXM-3", "CXM-4"]);
        let failed = HashMap::from([("CXM-1".to_string(), 990)]);
        let due = due_keys(&JiraCache::default(), &keys, 1_000, &none, None, &failed);
        assert_eq!(due, ["CXM-2", "CXM-3", "CXM-4", "CXM-5"]);
    }

    #[test]
    fn old_details_of_unlinked_keys_are_pruned_after_a_week() {
        let week = DETAIL_KEEP_SECS;
        let now = 10 * week;
        let mut cache = cache_with("CXM-1", now - week - 1, true);
        for (key, at) in [("CXM-2", now - week - 1), ("CXM-3", now - week + 1)] {
            cache.details.insert(
                key.to_string(),
                CachedDetail {
                    at,
                    issue: Some(issue(key)),
                },
            );
        }
        let mut failed = HashMap::from([("CXM-1".to_string(), now - 301)]);
        let live = HashSet::from(["CXM-1".to_string()]);
        prune_details(&mut cache, &mut failed, &live, now);
        let kept: Vec<&str> = cache.details.keys().map(String::as_str).collect();
        assert_eq!(kept, ["CXM-1", "CXM-3"]);
        assert!(failed.is_empty());
    }
}
