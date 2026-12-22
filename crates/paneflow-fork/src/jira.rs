use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::links::JiraKey;
use crate::text::{clean_line, is_invisible, strip_hidden};

pub const DEFAULT_JQL: &str =
    "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC";
pub const DEFAULT_FIRST_MESSAGE: &str =
    "Work on Jira issue {key}: {summary}. Read it with your Jira tools first.";
pub const TOKEN_ENV: &str = "PANEFLOW_JIRA_API_TOKEN";

const MESSAGE_SUMMARY_CHARS: usize = 200;
const SUMMARY_CHARS: usize = 255;
const LABEL_CHARS: usize = 40;
const CACHE_VERSION: u64 = 1;
const CACHE_ISSUES_CAP: usize = 500;
const CACHE_DETAILS_CAP: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JiraSettings {
    pub site: String,
    pub email: String,
    pub jql: String,
    pub first_message: String,
}

impl Default for JiraSettings {
    fn default() -> Self {
        Self {
            site: String::new(),
            email: String::new(),
            jql: DEFAULT_JQL.to_string(),
            first_message: DEFAULT_FIRST_MESSAGE.to_string(),
        }
    }
}

impl JiraSettings {
    pub fn is_connected_shape(&self) -> bool {
        self.valid_site().is_some()
            && normalize_email(&self.email).as_deref() == Some(self.email.as_str())
    }

    pub fn valid_site(&self) -> Option<&str> {
        (normalize_site(&self.site).as_deref() == Some(self.site.as_str()))
            .then_some(self.site.as_str())
    }

    pub fn encode(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn decode(text: &str) -> JiraSettings {
        serde_json::from_str(text).unwrap_or_default()
    }
}

pub fn normalize_site(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let scheme = trimmed.get(..8)?;
    if !scheme.eq_ignore_ascii_case("https://") {
        return None;
    }
    let rest = &trimmed[8..];
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let valid = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-']);
    valid.then(|| format!("https://{}", host.to_ascii_lowercase()))
}

pub fn normalize_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (local, domain) = trimmed.split_once('@')?;
    let valid = !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control());
    valid.then(|| trimmed.to_string())
}

pub fn first_message(template: &str, key: &JiraKey, summary: &str) -> String {
    let line: String = summary
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|&c| !c.is_control() && !is_invisible(c))
        .collect();
    let line: String = line.trim().chars().take(MESSAGE_SUMMARY_CHARS).collect();
    let mut out = String::with_capacity(template.len() + line.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("{key}") {
            out.push_str(key.as_str());
            rest = after;
        } else if let Some(after) = tail.strip_prefix("{summary}") {
            out.push_str(&line);
            rest = after;
        } else {
            out.push('{');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    strip_hidden(&out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusCategory {
    ToDo,
    InProgress,
    Done,
    Unknown,
}

impl StatusCategory {
    pub fn from_key(key: &str) -> StatusCategory {
        match key {
            "new" => StatusCategory::ToDo,
            "indeterminate" => StatusCategory::InProgress,
            "done" => StatusCategory::Done,
            _ => StatusCategory::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraIssue {
    pub key: JiraKey,
    pub summary: String,
    pub status: String,
    pub category: StatusCategory,
    pub priority: Option<String>,
}

impl JiraIssue {
    fn cleaned(self) -> JiraIssue {
        JiraIssue {
            summary: clean_line(&self.summary, SUMMARY_CHARS),
            status: clean_line(&self.status, LABEL_CHARS),
            priority: self
                .priority
                .map(|priority| clean_line(&priority, LABEL_CHARS))
                .filter(|priority| !priority.is_empty()),
            ..self
        }
    }
}

pub fn parse_search(body: &serde_json::Value) -> Vec<JiraIssue> {
    body.get("issues")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(parse_issue)
        .collect()
}

pub fn parse_issue(body: &serde_json::Value) -> Option<JiraIssue> {
    let key = JiraKey::parse(body.get("key")?.as_str()?)?;
    let fields = body.get("fields");
    let text = |path: &[&str]| -> Option<String> {
        let mut value = fields?;
        for step in path {
            value = value.get(step)?;
        }
        value.as_str().map(str::to_string)
    };
    let issue = JiraIssue {
        key,
        summary: text(&["summary"]).unwrap_or_default(),
        status: text(&["status", "name"]).unwrap_or_default(),
        category: text(&["status", "statusCategory", "key"])
            .map_or(StatusCategory::Unknown, |key| {
                StatusCategory::from_key(&key)
            }),
        priority: text(&["priority", "name"]),
    };
    Some(issue.cleaned())
}

pub fn browse_url(site: &str, key: &JiraKey) -> String {
    format!("{site}/browse/{}", key.as_str())
}

pub fn basic_auth(email: &str, token: &str) -> String {
    let pair = format!("{email}:{token}");
    format!(
        "Basic {}",
        paneflow_host::protocol::encode_data(pair.as_bytes())
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedDetail {
    pub at: u64,
    pub issue: Option<JiraIssue>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JiraCache {
    pub fetched_at: Option<u64>,
    pub issues: Vec<JiraIssue>,
    pub details: BTreeMap<String, CachedDetail>,
}

#[derive(Serialize)]
struct CacheOut<'a> {
    version: u64,
    fetched_at: Option<u64>,
    issues: &'a [JiraIssue],
    details: &'a BTreeMap<String, CachedDetail>,
}

impl JiraCache {
    pub fn encode(&self) -> String {
        serde_json::to_string_pretty(&CacheOut {
            version: CACHE_VERSION,
            fetched_at: self.fetched_at,
            issues: &self.issues,
            details: &self.details,
        })
        .unwrap_or_default()
    }

    pub fn decode(text: &str) -> JiraCache {
        let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
            return JiraCache::default();
        };
        if root.get("version").and_then(serde_json::Value::as_u64) != Some(CACHE_VERSION) {
            return JiraCache::default();
        }
        let issues = root
            .get("issues")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| serde_json::from_value::<JiraIssue>(item.clone()).ok())
            .map(JiraIssue::cleaned)
            .take(CACHE_ISSUES_CAP)
            .collect();
        let mut details: Vec<(String, CachedDetail)> = root
            .get("details")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(raw, item)| {
                let key = JiraKey::parse(raw).filter(|key| key.as_str() == raw)?;
                let detail = serde_json::from_value::<CachedDetail>(item.clone()).ok()?;
                let detail = CachedDetail {
                    issue: detail.issue.map(JiraIssue::cleaned),
                    ..detail
                };
                Some((key.as_str().to_string(), detail))
            })
            .collect();
        details.sort_by(|a, b| b.1.at.cmp(&a.1.at).then_with(|| a.0.cmp(&b.0)));
        details.truncate(CACHE_DETAILS_CAP);
        let details = details.into_iter().collect();
        JiraCache {
            fetched_at: root.get("fetched_at").and_then(serde_json::Value::as_u64),
            issues,
            details,
        }
    }
}

pub fn jira_settings_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("jira.json")
}

pub fn jira_cache_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("jira-cache.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(raw: &str) -> JiraKey {
        JiraKey::parse(raw).expect("key")
    }

    fn issue(raw: &str, summary: &str, category: StatusCategory) -> JiraIssue {
        JiraIssue {
            key: key(raw),
            summary: summary.to_string(),
            status: "In Progress".to_string(),
            category,
            priority: Some("High".to_string()),
        }
    }

    #[test]
    fn sites_normalize_to_scheme_and_host() {
        assert_eq!(
            normalize_site("https://ipsos-cx.atlassian.net/jira/your-work").as_deref(),
            Some("https://ipsos-cx.atlassian.net")
        );
        assert_eq!(
            normalize_site("https://ipsos-cx.atlassian.net/").as_deref(),
            Some("https://ipsos-cx.atlassian.net")
        );
        assert_eq!(normalize_site("http://x.atlassian.net"), None);
        assert_eq!(
            normalize_site(" https://X.atlassian.net ").as_deref(),
            Some("https://x.atlassian.net")
        );
        assert_eq!(
            normalize_site("HTTPS://x.atlassian.net?a=b").as_deref(),
            Some("https://x.atlassian.net")
        );
        for bad in [
            "",
            "https://",
            "https:///path",
            "x.atlassian.net",
            "https://user@x.atlassian.net",
            "https://x .atlassian.net",
            "https://.atlassian.net",
        ] {
            assert_eq!(normalize_site(bad), None, "{bad}");
        }
    }

    #[test]
    fn emails_need_one_at_sign() {
        assert_eq!(
            normalize_email(" jan@ipsos.com\n").as_deref(),
            Some("jan@ipsos.com")
        );
        for bad in [
            "",
            "jan",
            "@ipsos.com",
            "jan@",
            "jan@@ipsos.com",
            "a@b@c",
            "j an@x.y",
        ] {
            assert_eq!(normalize_email(bad), None, "{bad}");
        }
    }

    #[test]
    fn settings_know_their_connected_shape_and_round_trip() {
        let mut settings = JiraSettings::default();
        assert_eq!(settings.jql, DEFAULT_JQL);
        assert_eq!(settings.first_message, DEFAULT_FIRST_MESSAGE);
        assert!(!settings.is_connected_shape());
        settings.site = "https://x.atlassian.net".to_string();
        assert_eq!(settings.valid_site(), Some("https://x.atlassian.net"));
        assert!(!settings.is_connected_shape());
        settings.email = "jan@x.com".to_string();
        assert!(settings.is_connected_shape());
        settings.site = "https://x.atlassian.net/".to_string();
        assert_eq!(settings.valid_site(), None);
        assert!(!settings.is_connected_shape());
        settings.site = "https://x.atlassian.net".to_string();
        settings.jql = "project = X".to_string();
        let text = settings.encode();
        assert!(!text.contains("token"));
        assert_eq!(JiraSettings::decode(&text), settings);
        let partial = JiraSettings::decode(r#"{"site":"https://y.atlassian.net"}"#);
        assert_eq!(partial.site, "https://y.atlassian.net");
        assert_eq!(partial.jql, DEFAULT_JQL);
        for junk in ["", "{", "[]", r#"{"site":5}"#] {
            assert_eq!(
                JiraSettings::decode(junk),
                JiraSettings::default(),
                "{junk}"
            );
        }
    }

    #[test]
    fn the_first_message_fills_key_and_a_one_line_summary() {
        let text = first_message(
            DEFAULT_FIRST_MESSAGE,
            &key("CXMDEV-1702"),
            "Fix the deploy\nand the second line",
        );
        assert_eq!(
            text,
            "Work on Jira issue CXMDEV-1702: Fix the deploy. Read it with your Jira tools first."
        );
        let long = "x".repeat(300);
        let cut = first_message("{summary}", &key("A1-1"), &long);
        assert_eq!(cut.chars().count(), 200);
        assert_eq!(
            first_message("{key} {summary} {other}", &key("A1-1"), "say {key}\r"),
            "A1-1 say {key} {other}"
        );
        assert_eq!(
            first_message("{key}", &key("A1-1"), "a\u{7}b\u{1b}[31m"),
            "A1-1"
        );
        assert_eq!(
            first_message("{summary}", &key("A1-1"), "a\u{7}b\u{1b}[31m"),
            "ab[31m"
        );
    }

    #[test]
    fn first_message_strips_hidden_text_from_summary_and_template() {
        assert_eq!(
            first_message(
                "Work on {key}\u{200B}: {summary}",
                &key("ABC-1"),
                "Fix\u{E0041} login\u{00AD}"
            ),
            "Work on ABC-1: Fix login"
        );
    }

    #[test]
    fn search_and_issue_bodies_parse() {
        let search = serde_json::json!({
            "issues": [
                {"id": "1", "key": "CXMDEV-1702", "fields": {
                    "summary": "Fix the deploy",
                    "status": {"name": "In Progress", "statusCategory": {"key": "indeterminate"}},
                    "priority": {"name": "High"}
                }},
                {"id": "2", "key": "CXMDEV-12", "fields": {
                    "summary": "Second",
                    "status": {"name": "To Do", "statusCategory": {"key": "new"}},
                    "priority": null
                }},
                {"id": "3", "key": "not a key", "fields": {}}
            ],
            "isLast": true
        });
        let issues = parse_search(&search);
        assert_eq!(issues.len(), 2);
        assert_eq!(
            issues[0],
            issue("CXMDEV-1702", "Fix the deploy", StatusCategory::InProgress)
        );
        assert_eq!(issues[1].key.as_str(), "CXMDEV-12");
        assert_eq!(issues[1].status, "To Do");
        assert_eq!(issues[1].category, StatusCategory::ToDo);
        assert_eq!(issues[1].priority, None);
        assert!(parse_search(&serde_json::json!({"errorMessages": []})).is_empty());

        let done = serde_json::json!({"key": "CXMDEV-9", "fields": {
            "summary": "Done one",
            "status": {"name": "Done", "statusCategory": {"key": "done"}}
        }});
        let parsed = parse_issue(&done).expect("issue");
        assert_eq!(parsed.category, StatusCategory::Done);
        assert_eq!(parsed.priority, None);
        assert_eq!(parsed.summary, "Done one");
        let odd = serde_json::json!({"key": "CXMDEV-10", "fields": {
            "status": {"name": "Odd", "statusCategory": {"key": "undefined"}}
        }});
        assert_eq!(
            parse_issue(&odd).expect("odd").category,
            StatusCategory::Unknown
        );
        assert_eq!(parse_issue(&serde_json::json!({})), None);
    }

    #[test]
    fn jira_text_is_cleaned_and_capped_before_it_is_stored() {
        let dirty = serde_json::json!({"key": "CXMDEV-7", "fields": {
            "summary": " Fix\u{202e} the\u{200d} deploy\nnow\u{0}! ",
            "status": {"name": "In\tReview\r\n", "statusCategory": {"key": "indeterminate"}},
            "priority": {"name": "P".repeat(60)}
        }});
        let parsed = parse_issue(&dirty).expect("issue");
        assert_eq!(parsed.summary, "Fix the deploy now!");
        assert_eq!(parsed.status, "In Review");
        assert_eq!(parsed.priority, Some("P".repeat(40)));
        let long = serde_json::json!({"key": "CXMDEV-8", "fields": {
            "summary": "s".repeat(300),
            "status": {"name": "x".repeat(50)},
            "priority": {"name": "\u{200b}\u{7}"}
        }});
        let parsed = parse_issue(&long).expect("issue");
        assert_eq!(parsed.summary.chars().count(), 255);
        assert_eq!(parsed.status.chars().count(), 40);
        assert_eq!(parsed.priority, None);
    }

    #[test]
    fn an_old_cache_with_dirty_text_decodes_clean() {
        let text = serde_json::json!({"version": CACHE_VERSION, "fetched_at": 1, "issues": [
            {"key": "CXMDEV-1", "summary": "a\u{202e}b\nc", "status": "S\u{0}",
             "category": "done", "priority": "\u{200b}High"}
        ], "details": {"CXMDEV-2": {"at": 3, "issue": {"key": "CXMDEV-2",
            "summary": "x\u{2066}y", "status": "s".repeat(50), "category": "done", "priority": null}}}})
        .to_string();
        let decoded = JiraCache::decode(&text);
        let listed = &decoded.issues[0];
        assert_eq!(listed.summary, "ab c");
        assert_eq!(listed.status, "S");
        assert_eq!(listed.priority.as_deref(), Some("High"));
        let detail = decoded.details["CXMDEV-2"].issue.as_ref().expect("detail");
        assert_eq!(detail.summary, "xy");
        assert_eq!(detail.status, "s".repeat(40));
    }

    #[test]
    fn the_cache_round_trips() {
        let mut cache = JiraCache {
            fetched_at: Some(100),
            issues: vec![issue("CXMDEV-1", "One", StatusCategory::ToDo)],
            details: BTreeMap::new(),
        };
        cache.details.insert(
            "CXMDEV-2".to_string(),
            CachedDetail {
                at: 5,
                issue: Some(issue("CXMDEV-2", "Two", StatusCategory::Done)),
            },
        );
        cache
            .details
            .insert("CXMDEV-3".to_string(), CachedDetail { at: 6, issue: None });
        let text = cache.encode();
        assert_eq!(JiraCache::decode(&text), cache);
        for junk in ["", "{", "[]", r#"{"version":2,"issues":[]}"#] {
            assert_eq!(JiraCache::decode(junk), JiraCache::default(), "{junk}");
        }
        let mixed = r#"{"version":1,"fetched_at":7,"issues":[
            {"key":"nope","summary":"","status":"","category":"done","priority":null},
            {"key":"CXMDEV-4","summary":"Four","status":"Done","category":"done","priority":null}],
            "details":{"bad key":{"at":1,"issue":null},"CXMDEV-5":{"at":2,"issue":null}}}"#;
        let decoded = JiraCache::decode(mixed);
        assert_eq!(decoded.fetched_at, Some(7));
        assert_eq!(decoded.issues.len(), 1);
        assert_eq!(decoded.details.keys().collect::<Vec<_>>(), ["CXMDEV-5"]);
    }

    #[test]
    fn the_jira_token_env_never_reaches_a_pane() {
        assert!(paneflow_host::env::INHERITED_AGENT_SESSION_ENV.contains(&TOKEN_ENV));
        assert!(paneflow_host::env::is_inherited_agent_session_env_key(
            TOKEN_ENV
        ));
        assert!(paneflow_host::env::is_forbidden_child_env_key(TOKEN_ENV));
    }

    #[test]
    fn basic_auth_encodes_email_and_token() {
        assert_eq!(basic_auth("a@b.c", "t"), "Basic YUBiLmM6dA==");
    }

    #[test]
    fn browse_urls_and_paths() {
        assert_eq!(
            browse_url("https://x.atlassian.net", &key("CXMDEV-1")),
            "https://x.atlassian.net/browse/CXMDEV-1"
        );
        let home = Path::new("/h");
        assert_eq!(
            jira_settings_path_in(home),
            home.join("fork").join("jira.json")
        );
        assert_eq!(
            jira_cache_path_in(home),
            home.join("fork").join("jira-cache.json")
        );
    }

    #[test]
    fn decode_keeps_the_newest_thousand_details() {
        let mut details = serde_json::Map::new();
        for n in 1..=1_005u64 {
            details.insert(
                format!("CXM-{n}"),
                serde_json::json!({"at": n, "issue": null}),
            );
        }
        let text = serde_json::json!({"version": CACHE_VERSION, "details": details}).to_string();
        let decoded = JiraCache::decode(&text);
        assert_eq!(decoded.details.len(), 1_000);
        assert!(decoded.details.contains_key("CXM-1005"));
        assert!(decoded.details.contains_key("CXM-6"));
        assert!(!decoded.details.contains_key("CXM-5"));
    }
}
