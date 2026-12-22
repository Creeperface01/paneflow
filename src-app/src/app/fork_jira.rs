use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity};
use paneflow_fork::JiraKey;
use paneflow_fork::jira::{
    self, CachedDetail, DEFAULT_FIRST_MESSAGE, DEFAULT_JQL, JiraCache, JiraIssue, JiraSettings,
    TOKEN_ENV, jira_cache_path_in, jira_settings_path_in, normalize_email, normalize_site,
};
use serde::{Deserialize, Serialize};

use crate::app::fork_jira_rail::FILTER_LABEL;
use crate::app::fork_resume::{FileSnapshot, WriteOrder, read_fork_file};
use crate::widgets::text_input::TextInput;
use crate::{PaneFlowApp, SidebarWidthAnimation};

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

struct SearchAsked {
    site: String,
    email: String,
    jql: String,
    epoch: u64,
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
    env_site: Option<String>,
    token_epoch: u64,
    token_pending: bool,
    pub(crate) cache: JiraCache,
    ui_path: Option<PathBuf>,
    ui_order: Arc<WriteOrder>,
    pub(crate) rail_open: bool,
    pub(crate) rail_animation: Option<SidebarWidthAnimation>,
    pub(crate) rail_filter_input: Entity<TextInput>,
    pub(crate) rail_error: Option<String>,
    pub(crate) rail_refreshing: bool,
    rail_last_attempt: Option<u64>,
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
        let ui_path = home.map(ui_path_in);
        let ui = ui_path
            .as_deref()
            .and_then(read_fork_file)
            .map(|text| ForkUi::decode(&text))
            .unwrap_or_default();
        let rail_filter_input = field("", FILTER_LABEL, FILTER_LABEL, cx);
        cx.observe(&rail_filter_input, |_, _, cx| cx.notify())
            .detach();
        let site_input = field(&settings.site, SITE_PLACEHOLDER, "Jira site", cx);
        let email_input = field(&settings.email, "name@company.com", "Jira email", cx);
        let token_input = cx.new(|cx| {
            TextInput::new("", "Paste the API token", cx)
                .with_accessible_name("Jira API token")
                .masked()
        });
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
            env_site: env_site(),
            token_epoch: 0,
            token_pending: false,
            cache,
            ui_path,
            ui_order: Arc::default(),
            rail_open: ui.jira_rail_open,
            rail_animation: None,
            rail_filter_input,
            rail_error: None,
            rail_refreshing: false,
            rail_last_attempt: None,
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
        if jira.rail_open {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |app, cx| app.fork_jira_refresh_rail_if_open(cx));
            })
            .detach();
        }
        jira
    }

    fn bound_env_token(&self) -> Option<Secret> {
        env_token_for_site(
            self.env_token.as_ref(),
            self.env_site.as_deref(),
            self.settings.valid_site(),
        )
    }

    fn connect_env_token(&mut self) -> bool {
        let Some(token) = self.bound_env_token() else {
            return false;
        };
        self.connect(Some(token), TokenSource::Env);
        true
    }

    pub(crate) fn env_token_ignored(&self) -> bool {
        self.env_token.is_some() && self.bound_env_token().is_none()
    }

    fn begin_token_read(&mut self, cx: &mut Context<PaneFlowApp>) {
        self.token_epoch += 1;
        self.token_pending = false;
        if self.connect_env_token() {
            return;
        }
        self.connect(None, TokenSource::None);
        let Some(site) = self.settings.valid_site() else {
            return;
        };
        let epoch = self.token_epoch;
        let read = cx.read_credentials(site);
        self.token_pending = true;
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |app, cx| {
                if app.fork_jira.token_epoch != epoch {
                    return;
                }
                app.fork_jira.token_pending = false;
                match result {
                    Ok(found) => app.fork_jira.adopt_stored(found),
                    Err(error) => log::warn!("paneflow-fork: cannot read the Jira token: {error}"),
                }
                app.fork_jira_refresh_rail_if_open(cx);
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
        self.token_epoch += 1;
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

    fn still_on(&self, site: &str, email: &str, epoch: u64) -> bool {
        answers_current(self.conn.as_ref(), self.token_epoch, site, email, epoch)
    }

    fn still_asks(&self, asked: &SearchAsked) -> bool {
        self.settings.jql == asked.jql && self.still_on(&asked.site, &asked.email, asked.epoch)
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

pub(crate) const SITE_ENV: &str = "PANEFLOW_JIRA_SITE";

static ENV_TOKEN: OnceLock<Option<Secret>> = OnceLock::new();
static ENV_SITE: OnceLock<Option<String>> = OnceLock::new();

pub(crate) unsafe fn take_env_token_before_threads() {
    let _ = ENV_TOKEN.set(env_token_from(std::env::var(TOKEN_ENV).ok()));
    let _ = ENV_SITE.set(env_site_from(std::env::var(SITE_ENV).ok()));
    unsafe {
        std::env::remove_var(TOKEN_ENV);
    }
}

fn env_token() -> Option<Secret> {
    captured_token(&ENV_TOKEN)
}

fn env_site() -> Option<String> {
    ENV_SITE.get().cloned().flatten()
}

fn env_site_from(value: Option<String>) -> Option<String> {
    normalize_site(&value?)
}

fn env_token_for_site(
    token: Option<&Secret>,
    env_site: Option<&str>,
    saved_site: Option<&str>,
) -> Option<Secret> {
    let token = token?;
    (env_site? == saved_site?).then(|| token.clone())
}

fn captured_token(cell: &OnceLock<Option<Secret>>) -> Option<Secret> {
    cell.get().cloned().flatten()
}

fn env_token_from(value: Option<String>) -> Option<Secret> {
    let value = value?;
    let token = value.trim();
    (!token.is_empty()).then(|| Secret(token.to_string()))
}

fn answers_current(
    conn: Option<&JiraConn>,
    token_epoch: u64,
    site: &str,
    email: &str,
    asked_epoch: u64,
) -> bool {
    asked_epoch == token_epoch && conn.is_some_and(|conn| conn.site == site && conn.email == email)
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
        self.fork_jira_clear_pause();
        self.fork_jira.clear_notice();
        if self.fork_jira_commit_inputs(cx) == Some(true) {
            self.fork_jira.begin_token_read(cx);
        }
        self.fork_jira_refresh_rail_if_open(cx);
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
        self.fork_jira_clear_pause();
        self.fork_jira.clear_notice();
        let Some(account_changed) = self.fork_jira_commit_inputs(cx) else {
            cx.notify();
            return;
        };
        self.fork_jira.token_epoch += 1;
        self.fork_jira.token_pending = false;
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
                            app.fork_jira_refresh_rail_if_open(cx);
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
        self.fork_jira.token_pending = false;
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
        self.fork_links
            .refollow_on_jira_change(self.fork_jira.token_epoch);
        self.fork_refresh_branch_links(cx);
        self.fork_jira_refresh_rail_if_open(cx);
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

    pub(crate) fn fork_jira_clear_pause(&mut self) {
        self.fork_jira.paused_until = None;
        self.fork_jira.detail_failed_at.clear();
        self.fork_jira.rail_last_attempt = None;
    }

    pub(crate) fn fork_jira_rail_set_up(&self) -> bool {
        self.fork_jira.conn.is_some()
            || (self.fork_jira.token_pending && self.fork_jira.settings.is_connected_shape())
    }

    pub(crate) fn fork_jira_refresh_rail_if_open(&mut self, cx: &mut Context<Self>) {
        if self.fork_jira.rail_open {
            self.fork_refresh_jira_issues(false, cx);
        }
    }

    pub(crate) fn fork_refresh_jira_issues(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(conn) = self.fork_jira.conn.clone() else {
            return;
        };
        if self.fork_jira.rail_refreshing {
            return;
        }
        if force {
            self.fork_jira_clear_pause();
        }
        let now = unix_now();
        if !rail_needs_refresh(
            self.fork_jira.rail_last_attempt,
            now,
            self.fork_jira.paused_until,
            force,
        ) {
            return;
        }
        self.fork_jira.rail_last_attempt = Some(now);
        self.fork_jira.rail_refreshing = true;
        let jql = self.fork_jira.settings.jql.clone();
        let asked = SearchAsked {
            site: conn.site.clone(),
            email: conn.email.clone(),
            jql: jql.clone(),
            epoch: self.fork_jira.token_epoch,
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || jira_search(&conn.site, &conn, &jql)).await;
            let _ = this.update(cx, |app, cx| {
                app.fork_jira.rail_refreshing = false;
                if !app.fork_jira.still_asks(&asked) {
                    app.fork_jira.rail_last_attempt = None;
                    app.fork_jira_refresh_rail_if_open(cx);
                    cx.notify();
                    return;
                }
                let now = unix_now();
                match result {
                    Ok(issues) => {
                        app.fork_jira.rail_error = None;
                        app.fork_jira.cache.issues = issues;
                        app.fork_jira.cache.fetched_at = Some(now);
                        app.fork_jira_persist_cache(cx);
                    }
                    Err(error) => {
                        if let Some(until) = pause_until_after(&error, now) {
                            app.fork_jira.paused_until = Some(until);
                        }
                        app.fork_jira.rail_error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn fork_jira_persist_ui(&self, cx: &mut Context<Self>) {
        let Some(path) = self.fork_jira.ui_path.clone() else {
            return;
        };
        let ui = ForkUi {
            jira_rail_open: self.fork_jira.rail_open,
        };
        let snapshot = FileSnapshot::issue(path, ui.encode(), &self.fork_jira.ui_order);
        cx.background_spawn(smol::unblock(move || {
            if let Err(error) = snapshot.write() {
                log::warn!("paneflow-fork: cannot write the fork UI state: {error}");
            }
        }))
        .detach();
    }

    pub(crate) fn fork_jira_detail_arrived(&mut self, key: &JiraKey, cx: &mut Context<Self>) {
        self.fork_jira_persist_cache(cx);
        cx.notify();
        for (conversation, surface) in self.fork_links.take_awaiting(key.as_str()) {
            self.fork_follow_folder(&conversation, surface, cx);
        }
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
        let (site, email) = (conn.site.clone(), conn.email.clone());
        let epoch = self.fork_jira.token_epoch;
        cx.spawn(async move |this, cx| {
            let asked = key.clone();
            let result = smol::unblock(move || jira_issue(&conn.site, &conn, &asked)).await;
            let _ = this.update(cx, |app, cx| {
                app.fork_jira.inflight.remove(key.as_str());
                if !app.fork_jira.still_on(&site, &email, epoch) {
                    return;
                }
                let now = unix_now();
                match result {
                    Ok(issue) => {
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
                        if let Some(message) = detail_rail_error(&error) {
                            app.fork_jira.rail_error = Some(message);
                        }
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
        if account_changed {
            let jira = &mut self.fork_jira;
            forget_account_issues(
                &mut jira.cache,
                &mut jira.detail_failed_at,
                &mut jira.rail_error,
            );
            self.fork_jira_persist_cache(cx);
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
const RAIL_FRESH_SECS: u64 = 300;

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

fn detail_rail_error(error: &JiraError) -> Option<String> {
    matches!(error, JiraError::Unauthorized).then(|| error.to_string())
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

pub(crate) fn rail_needs_refresh(
    last_attempt: Option<u64>,
    now: u64,
    paused_until: Option<u64>,
    force: bool,
) -> bool {
    if force {
        return true;
    }
    if paused_until.is_some_and(|until| now < until) {
        return false;
    }
    last_attempt.is_none_or(|at| now.saturating_sub(at) >= RAIL_FRESH_SECS)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct ForkUi {
    jira_rail_open: bool,
}

impl ForkUi {
    fn encode(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    fn decode(text: &str) -> ForkUi {
        serde_json::from_str(text).unwrap_or_default()
    }
}

fn forget_account_issues(
    cache: &mut JiraCache,
    failed_at: &mut HashMap<String, u64>,
    rail_error: &mut Option<String>,
) {
    *cache = JiraCache::default();
    failed_at.clear();
    *rail_error = None;
}

fn ui_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("ui.json")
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
    fn env_token_is_used_only_for_its_site() {
        let token = Secret("tok".to_string());
        let site = "https://a.atlassian.net";
        let used = env_token_for_site(Some(&token), Some(site), Some(site)).expect("bound");
        assert_eq!(used.expose(), "tok");
        assert!(
            env_token_for_site(Some(&token), Some(site), Some("https://b.atlassian.net")).is_none()
        );
        assert!(env_token_for_site(Some(&token), None, Some(site)).is_none());
        assert!(env_token_for_site(Some(&token), Some(site), None).is_none());
        assert!(env_token_for_site(None, Some(site), Some(site)).is_none());
        assert_eq!(
            env_site_from(Some(" HTTPS://A.Atlassian.net/x ".to_string())).as_deref(),
            Some(site)
        );
        assert!(env_site_from(Some("http://a.atlassian.net".to_string())).is_none());
        assert!(env_site_from(None).is_none());
    }

    fn bare_jira(
        site: &str,
        env_token: Option<Secret>,
        env_site: Option<&str>,
        cx: &mut gpui::TestAppContext,
    ) -> ForkJira {
        let input = |cx: &mut gpui::TestAppContext| cx.new(|cx| TextInput::new("", "", cx));
        ForkJira {
            settings: JiraSettings {
                site: site.to_string(),
                email: "a@b.c".to_string(),
                ..JiraSettings::default()
            },
            settings_path: None,
            settings_order: Arc::default(),
            cache_path: None,
            cache_order: Arc::default(),
            inflight: HashSet::new(),
            detail_failed_at: HashMap::new(),
            paused_until: None,
            conn: None,
            token_source: TokenSource::None,
            env_token,
            env_site: env_site.map(str::to_string),
            token_epoch: 0,
            token_pending: false,
            cache: JiraCache::default(),
            ui_path: None,
            ui_order: Arc::default(),
            rail_open: false,
            rail_animation: None,
            rail_filter_input: input(cx),
            rail_error: None,
            rail_refreshing: false,
            rail_last_attempt: None,
            site_input: input(cx),
            email_input: input(cx),
            token_input: input(cx),
            jql_input: input(cx),
            first_message_input: input(cx),
            settings_notice: None,
            notice_is_error: false,
            replacing_token: false,
            testing: false,
        }
    }

    #[gpui::test]
    fn a_site_edit_moves_off_the_env_token(cx: &mut gpui::TestAppContext) {
        let env_site = "https://a.atlassian.net";
        let mut jira = bare_jira(
            env_site,
            Some(Secret(TOKEN.to_string())),
            Some(env_site),
            cx,
        );
        assert!(!jira.env_token_ignored());
        assert!(jira.connect_env_token());
        assert_eq!(jira.token_source, TokenSource::Env);
        assert!(jira.conn.is_some());

        jira.settings.site = "https://b.atlassian.net".to_string();
        assert!(jira.env_token_ignored());
        assert!(!jira.connect_env_token());
        jira.connect(None, TokenSource::None);
        assert_ne!(jira.token_source, TokenSource::Env);
        assert!(jira.conn.is_none());
        assert!(jira.env_token_ignored());

        jira.settings.site = env_site.to_string();
        assert!(!jira.env_token_ignored());
        assert!(jira.connect_env_token());
        assert_eq!(jira.token_source, TokenSource::Env);
        assert_eq!(jira.conn.as_ref().map(|c| c.site.as_str()), Some(env_site));
    }

    #[test]
    fn the_env_token_is_read_from_the_value_captured_at_launch() {
        let never_captured = OnceLock::new();
        assert!(captured_token(&never_captured).is_none());
        let captured = OnceLock::new();
        assert!(
            captured
                .set(env_token_from(Some(" tok \n".to_string())))
                .is_ok()
        );
        let token = captured_token(&captured).expect("token");
        assert_eq!(token.expose(), "tok");
        assert_eq!(format!("{token:?}"), "Secret(..)");
        assert!(env_token_from(Some("   ".to_string())).is_none());
        assert!(env_token_from(None).is_none());
    }

    #[test]
    fn an_answer_counts_only_for_the_connection_and_token_that_asked() {
        let asked = conn("https://x.atlassian.net");
        let current = Some(&asked);
        let (site, email) = (asked.site.as_str(), asked.email.as_str());
        assert!(answers_current(current, 7, site, email, 7));
        assert!(!answers_current(current, 8, site, email, 7));
        assert!(!answers_current(
            current,
            7,
            "https://y.atlassian.net",
            email,
            7
        ));
        assert!(!answers_current(current, 7, site, "other@b.c", 7));
        assert!(!answers_current(None, 7, site, email, 7));
    }

    #[test]
    fn a_refused_detail_tells_the_rail_but_other_detail_errors_do_not() {
        assert_eq!(
            detail_rail_error(&JiraError::Unauthorized),
            Some(JiraError::Unauthorized.to_string())
        );
        for quiet in [
            JiraError::Status(404),
            JiraError::Status(500),
            JiraError::Network("the connection failed".to_string()),
            JiraError::Parse,
        ] {
            assert_eq!(detail_rail_error(&quiet), None, "{quiet:?}");
        }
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

    #[test]
    fn the_rail_refreshes_when_forced_unfetched_or_older_than_five_minutes() {
        assert!(rail_needs_refresh(None, 1_000, None, false));
        assert!(!rail_needs_refresh(Some(1_000), 1_000, None, false));
        assert!(!rail_needs_refresh(Some(1_000), 1_299, None, false));
        assert!(rail_needs_refresh(Some(1_000), 1_300, None, false));
        assert!(rail_needs_refresh(Some(1_000), 9_999, None, false));
        assert!(rail_needs_refresh(Some(1_000), 1_001, None, true));
        assert!(rail_needs_refresh(Some(1_000), 1_000, None, true));
    }

    #[test]
    fn an_unauthorized_refresh_waits_for_the_next_tick() {
        let at = 1_000;
        let paused = pause_until_after(&JiraError::Unauthorized, at);
        assert_eq!(paused, Some(at + 300));
        for later in [at + 30, at + 299] {
            assert!(
                !rail_needs_refresh(Some(at), later, paused, false),
                "{later}"
            );
            assert!(!rail_needs_refresh(None, later, paused, false), "{later}");
            assert!(rail_needs_refresh(Some(at), later, paused, true), "{later}");
        }
        assert!(rail_needs_refresh(Some(at), at + 300, paused, false));
        assert!(rail_needs_refresh(Some(at), at + 300, paused, true));
    }

    #[test]
    fn ui_state_round_trips() {
        for open in [true, false] {
            let ui = ForkUi {
                jira_rail_open: open,
            };
            assert_eq!(ForkUi::decode(&ui.encode()), ui);
        }
        let written: serde_json::Value = serde_json::from_str(
            &ForkUi {
                jira_rail_open: true,
            }
            .encode(),
        )
        .expect("json");
        assert_eq!(written, serde_json::json!({"jira_rail_open": true}));
        assert_eq!(ForkUi::decode("not json"), ForkUi::default());
        assert_eq!(ForkUi::decode("{}"), ForkUi::default());
        assert!(!ForkUi::default().jira_rail_open);
        assert_eq!(
            ui_path_in(Path::new("home")),
            Path::new("home").join("fork").join("ui.json")
        );
    }

    #[test]
    fn an_account_change_forgets_the_previous_accounts_issues() {
        let mut cache = cache_with("CXM-1", 1_000, true);
        cache.issues = vec![issue("CXM-1"), issue("CXM-2")];
        cache.fetched_at = Some(1_000);
        let mut failed_at = HashMap::from([("CXM-3".to_string(), 1_000)]);
        let mut rail_error = Some("Jira refused the token".to_string());
        forget_account_issues(&mut cache, &mut failed_at, &mut rail_error);
        assert!(cache.issues.is_empty());
        assert_eq!(cache.fetched_at, None);
        assert!(cache.details.is_empty());
        assert!(failed_at.is_empty());
        assert_eq!(rail_error, None);
        assert_eq!(JiraCache::decode(&cache.encode()), JiraCache::default());
    }
}
