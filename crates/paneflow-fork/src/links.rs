use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

pub const LINKS_PER_CONVERSATION_CAP: usize = 32;
pub const DISMISSED_CAP: usize = 64;
pub const LINKS_CAP: usize = 1000;

const FILE_VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct JiraKey(String);

impl JiraKey {
    pub fn parse(raw: &str) -> Option<JiraKey> {
        let trimmed = raw.trim();
        let candidate = if starts_with_scheme(trimmed) {
            let without_extras = trimmed.split(['?', '#']).next().unwrap_or_default();
            let (_, key) = without_extras.rsplit_once("/browse/")?;
            key
        } else {
            trimmed
        };
        let upper = candidate.to_ascii_uppercase();
        valid_key(&upper).then_some(JiraKey(upper))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for JiraKey {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        JiraKey::parse(&raw).ok_or_else(|| "not a Jira issue key".to_string())
    }
}

impl From<JiraKey> for String {
    fn from(key: JiraKey) -> String {
        key.0
    }
}

fn starts_with_scheme(text: &str) -> bool {
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn valid_key(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    let mut chars = project.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_uppercase());
    first_ok
        && project.len() >= 2
        && project
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !number.starts_with('0')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
}

pub const GITHUB_HOST: &str = "github.com";

static TRUSTED_PR_HOSTS: OnceLock<Vec<String>> = OnceLock::new();

pub fn trust_pr_hosts(hosts: Vec<String>) {
    let _ = TRUSTED_PR_HOSTS.set(hosts);
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

pub fn gh_config_hosts(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.starts_with(|c: char| c.is_whitespace() || c == '#' || c == '-'))
        .filter_map(|line| {
            let (key, after) = line.split_once(':')?;
            let after = after.trim();
            if !after.is_empty() && !after.starts_with('#') {
                return None;
            }
            let key = key.trim_end();
            let key = key
                .strip_prefix('"')
                .and_then(|k| k.strip_suffix('"'))
                .or_else(|| key.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')))
                .unwrap_or(key);
            valid_host(key).then(|| key.to_ascii_lowercase())
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PrUrl {
    host: String,
    owner: String,
    repo: String,
    number: u64,
}

impl PrUrl {
    pub fn parse(raw: &str) -> Option<PrUrl> {
        let trusted = TRUSTED_PR_HOSTS
            .get()
            .map(Vec::as_slice)
            .unwrap_or_default();
        PrUrl::parse_with_hosts(raw, trusted)
    }

    pub fn parse_with_hosts(raw: &str, trusted: &[String]) -> Option<PrUrl> {
        let trimmed = raw.trim();
        let scheme = trimmed.get(..8)?;
        if !scheme.eq_ignore_ascii_case("https://") {
            return None;
        }
        let rest = &trimmed[8..];
        let (host, path) = rest.split_once('/')?;
        if !valid_host(host) {
            return None;
        }
        let host = host.to_ascii_lowercase();
        if host != GITHUB_HOST && !trusted.contains(&host) {
            return None;
        }
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let mut segments = path.split('/');
        let owner = segments.next()?;
        let repo = segments.next()?;
        if segments.next()? != "pull" {
            return None;
        }
        let number = segments.next()?;
        if !valid_name(owner) || !valid_name(repo) {
            return None;
        }
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let number: u64 = number.parse().ok()?;
        if number == 0 {
            return None;
        }
        Some(PrUrl {
            host,
            owner: owner.to_ascii_lowercase(),
            repo: repo.to_ascii_lowercase(),
            number,
        })
    }

    pub fn url(&self) -> String {
        format!(
            "https://{}/{}/{}/pull/{}",
            self.host, self.owner, self.repo, self.number
        )
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }
}

impl TryFrom<String> for PrUrl {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        PrUrl::parse(&raw).ok_or_else(|| "not a pull request URL".to_string())
    }
}

impl From<PrUrl> for String {
    fn from(url: PrUrl) -> String {
        url.url()
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkValue {
    Jira(JiraKey),
    Pr(PrUrl),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkSource {
    Launch,
    Claude,
    Branch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub value: LinkValue,
    pub source: LinkSource,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ConversationLinks {
    links: Vec<Link>,
    dismissed: Vec<LinkValue>,
    folder: Option<String>,
}

impl ConversationLinks {
    pub fn add(&mut self, value: LinkValue, source: LinkSource) -> bool {
        if source == LinkSource::Branch {
            if self.dismissed.contains(&value) || self.position(&value).is_some() {
                return false;
            }
            return self.push(value, source);
        }
        let mut changed = false;
        if let Some(at) = self.dismissed.iter().position(|v| *v == value) {
            self.dismissed.remove(at);
            changed = true;
        }
        match self.position(&value) {
            Some(at) if self.links[at].source == LinkSource::Branch => {
                self.links[at].source = source;
                true
            }
            Some(_) => changed,
            None => self.push(value, source) || changed,
        }
    }

    pub fn set_branch(&mut self, values: Vec<LinkValue>) -> bool {
        let mut wanted: Vec<LinkValue> = Vec::new();
        for value in values {
            let blocked = self.dismissed.contains(&value)
                || wanted.contains(&value)
                || self
                    .links
                    .iter()
                    .any(|l| l.source != LinkSource::Branch && l.value == value);
            if !blocked {
                wanted.push(value);
            }
        }
        let current: Vec<&LinkValue> = self
            .links
            .iter()
            .filter(|l| l.source == LinkSource::Branch)
            .map(|l| &l.value)
            .collect();
        if current.iter().copied().eq(wanted.iter()) {
            return false;
        }
        self.links.retain(|l| l.source != LinkSource::Branch);
        for value in wanted {
            self.push(value, LinkSource::Branch);
        }
        true
    }

    pub fn dismiss(&mut self, value: &LinkValue) -> bool {
        let before = self.links.len();
        self.links.retain(|l| l.value != *value);
        let mut changed = self.links.len() != before;
        if !self.dismissed.contains(value) {
            if self.dismissed.len() >= DISMISSED_CAP {
                self.dismissed.remove(0);
            }
            self.dismissed.push(value.clone());
            changed = true;
        }
        changed
    }

    pub fn jira_keys(&self) -> Vec<&JiraKey> {
        self.links
            .iter()
            .filter_map(|l| match &l.value {
                LinkValue::Jira(key) => Some(key),
                LinkValue::Pr(_) => None,
            })
            .collect()
    }

    pub fn pull_requests(&self) -> Vec<&PrUrl> {
        self.links
            .iter()
            .filter_map(|l| match &l.value {
                LinkValue::Pr(url) => Some(url),
                LinkValue::Jira(_) => None,
            })
            .collect()
    }

    pub fn branch_pull_requests(&self) -> Vec<&PrUrl> {
        self.links
            .iter()
            .filter(|l| l.source == LinkSource::Branch)
            .filter_map(|l| match &l.value {
                LinkValue::Pr(url) => Some(url),
                LinkValue::Jira(_) => None,
            })
            .collect()
    }

    pub fn folder(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    pub fn set_folder(&mut self, folder: Option<String>) -> bool {
        if self.folder == folder {
            return false;
        }
        self.folder = folder;
        true
    }

    pub fn carried(&self) -> ConversationLinks {
        ConversationLinks {
            links: self
                .links
                .iter()
                .filter(|l| l.source != LinkSource::Branch)
                .cloned()
                .collect(),
            dismissed: self.dismissed.clone(),
            folder: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && self.dismissed.is_empty() && self.folder.is_none()
    }

    fn position(&self, value: &LinkValue) -> Option<usize> {
        self.links.iter().position(|l| l.value == *value)
    }

    fn push(&mut self, value: LinkValue, source: LinkSource) -> bool {
        if self.links.len() >= LINKS_PER_CONVERSATION_CAP {
            return false;
        }
        self.links.push(Link { value, source });
        true
    }
}

#[derive(Debug, Default)]
pub struct LinkStore {
    conversations: BTreeMap<String, ConversationLinks>,
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u64,
    conversations: &'a BTreeMap<String, ConversationLinks>,
}

impl LinkStore {
    pub fn get(&self, id: &str) -> Option<&ConversationLinks> {
        self.conversations.get(id)
    }

    pub fn entry(&mut self, id: &str) -> &mut ConversationLinks {
        self.conversations.entry(id.to_string()).or_default()
    }

    pub fn carry_over(&mut self, from: &str, to: &str) -> bool {
        if from == to {
            return false;
        }
        let Some(source) = self.conversations.get(from) else {
            return false;
        };
        let carried = source.carried();
        if carried.is_empty() {
            return false;
        }
        let target = self.entry(to);
        let mut changed = false;
        for value in carried.dismissed {
            if target.position(&value).is_none() && !target.dismissed.contains(&value) {
                if target.dismissed.len() >= DISMISSED_CAP {
                    target.dismissed.remove(0);
                }
                target.dismissed.push(value);
                changed = true;
            }
        }
        for link in carried.links {
            changed |= target.add(link.value, link.source);
        }
        changed
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        let before = self.conversations.len();
        self.conversations.retain(|id, _| keep(id));
        self.conversations.len() != before
    }

    pub fn encode(&self) -> String {
        let live: BTreeMap<String, ConversationLinks> = self
            .conversations
            .iter()
            .filter(|(_, links)| !links.is_empty())
            .map(|(id, links)| (id.clone(), links.clone()))
            .collect();
        serde_json::to_string_pretty(&FileOut {
            version: FILE_VERSION,
            conversations: &live,
        })
        .unwrap_or_default()
    }

    pub fn decode(text: &str) -> LinkStore {
        let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
            return LinkStore::default();
        };
        if root.get("version").and_then(serde_json::Value::as_u64) != Some(FILE_VERSION) {
            return LinkStore::default();
        }
        let Some(conversations) = root
            .get("conversations")
            .and_then(serde_json::Value::as_object)
        else {
            return LinkStore::default();
        };
        let mut store = LinkStore::default();
        for (id, raw) in conversations.iter().take(LINKS_CAP) {
            let links = decode_conversation(raw);
            if !links.is_empty() {
                store.conversations.insert(id.clone(), links);
            }
        }
        store
    }
}

fn decode_conversation(raw: &serde_json::Value) -> ConversationLinks {
    let mut links = ConversationLinks::default();
    for item in raw
        .get("links")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Ok(link) = serde_json::from_value::<Link>(item.clone())
            && links.position(&link.value).is_none()
        {
            links.push(link.value, link.source);
        }
    }
    for item in raw
        .get("dismissed")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Ok(value) = serde_json::from_value::<LinkValue>(item.clone())
            && links.dismissed.len() < DISMISSED_CAP
            && !links.dismissed.contains(&value)
        {
            links.dismissed.push(value);
        }
    }
    links.folder = raw
        .get("folder")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    links
}

pub fn links_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("links.json")
}

pub fn jira_key_in_branch(branch: &str) -> Option<JiraKey> {
    let bytes = branch.as_bytes();
    for (hyphen, byte) in bytes.iter().enumerate() {
        if *byte != b'-' {
            continue;
        }
        let mut start = hyphen;
        while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
            start -= 1;
        }
        let mut end = hyphen + 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if start == hyphen || end == hyphen + 1 {
            continue;
        }
        if let Some(key) = JiraKey::parse(&branch[start..end]) {
            return Some(key);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jira(raw: &str) -> LinkValue {
        LinkValue::Jira(JiraKey::parse(raw).expect("key"))
    }

    fn pr(raw: &str) -> LinkValue {
        LinkValue::Pr(PrUrl::parse(raw).expect("pr"))
    }

    #[test]
    fn jira_keys_parse_canonically() {
        let parse = |raw: &str| JiraKey::parse(raw).map(|key| key.as_str().to_string());
        assert_eq!(parse("cxmdev-1683").as_deref(), Some("CXMDEV-1683"));
        assert_eq!(parse(" CXMDEV-1683\n").as_deref(), Some("CXMDEV-1683"));
        assert_eq!(
            parse("https://ipsos-cx.atlassian.net/browse/CXMDEV-1683?focusedCommentId=1")
                .as_deref(),
            Some("CXMDEV-1683")
        );
        for bad in ["UTF-8x", "CXMDEV-0", "1ABC-2", "CXMDEV", ""] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn pull_request_urls_parse_canonically() {
        let parsed = PrUrl::parse("https://GitHub.com/Owner/elis/pull/491/files#diff").expect("pr");
        assert_eq!(parsed.url(), "https://github.com/owner/elis/pull/491");
        assert_eq!(parsed.number(), 491);
        assert_eq!(parsed.repo(), "elis");
        for bad in [
            "http://github.com/o/r/pull/1",
            "https://github.com/o/r/issues/1",
            "https://github.com/o/r/pull/0",
            "github.com/o/r/pull/1",
        ] {
            assert!(PrUrl::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_pull_request_url_ignores_the_case_of_its_owner_and_repo() {
        let mixed = PrUrl::parse("https://github.com/Foo/Bar/pull/1").expect("pr");
        let lower = PrUrl::parse("https://github.com/foo/bar/pull/1").expect("pr");
        assert_eq!(mixed, lower);
        assert_eq!(mixed.url(), "https://github.com/foo/bar/pull/1");
        assert_eq!(mixed.repo(), "bar");
        let saved = r#"{"version":1,"conversations":{"c":{"links":[
            {"value":{"pr":"https://github.com/Foo/Bar/pull/1"},"source":"claude"},
            {"value":{"pr":"https://github.com/foo/bar/pull/1"},"source":"branch"}],
            "dismissed":[],"folder":null}}}"#;
        let decoded = LinkStore::decode(saved);
        let held = decoded.get("c").expect("c");
        assert_eq!(held.pull_requests(), vec![&lower]);
    }

    #[test]
    fn a_claude_report_wins_over_a_dismissal_but_a_branch_link_does_not() {
        let mut links = ConversationLinks::default();
        let value = jira("CXMDEV-1");
        assert!(links.add(value.clone(), LinkSource::Claude));
        assert!(links.dismiss(&value));
        assert!(links.jira_keys().is_empty());
        assert!(!links.add(value.clone(), LinkSource::Branch));
        assert!(links.jira_keys().is_empty());
        assert!(links.add(value.clone(), LinkSource::Claude));
        assert_eq!(links.jira_keys().len(), 1);
        assert!(links.dismiss(&value));
        assert!(!links.set_branch(vec![value]));
        assert!(links.jira_keys().is_empty());
    }

    #[test]
    fn a_branch_link_is_upgraded_by_a_claude_report_and_survives_a_branch_change() {
        let mut links = ConversationLinks::default();
        let value = jira("CXMDEV-2");
        assert!(links.add(value.clone(), LinkSource::Branch));
        assert!(links.add(value.clone(), LinkSource::Claude));
        assert!(!links.add(value.clone(), LinkSource::Launch));
        assert!(!links.set_branch(vec![]));
        assert_eq!(links.jira_keys().len(), 1);
        assert_eq!(links.carried().jira_keys().len(), 1);
    }

    #[test]
    fn set_branch_replaces_only_branch_links() {
        let mut links = ConversationLinks::default();
        assert!(links.add(jira("CXMDEV-1"), LinkSource::Launch));
        assert!(links.set_branch(vec![jira("CXMDEV-2"), pr("https://github.com/o/r/pull/3")]));
        assert_eq!(links.jira_keys().len(), 2);
        assert!(!links.set_branch(vec![jira("CXMDEV-2"), pr("https://github.com/o/r/pull/3")]));
        assert!(links.set_branch(vec![jira("CXMDEV-1")]));
        let keys: Vec<&str> = links.jira_keys().iter().map(|k| k.as_str()).collect();
        assert_eq!(keys, ["CXMDEV-1"]);
        assert!(links.pull_requests().is_empty());
    }

    #[test]
    fn carry_over_keeps_launch_and_claude_links_and_dismissals_but_no_branch_links() {
        let mut store = LinkStore::default();
        {
            let from = store.entry("a");
            from.add(jira("CXMDEV-1"), LinkSource::Launch);
            from.add(pr("https://github.com/o/r/pull/2"), LinkSource::Claude);
            from.add(jira("CXMDEV-3"), LinkSource::Branch);
            from.dismiss(&jira("CXMDEV-4"));
            from.set_folder(Some("/work".to_string()));
        }
        assert!(store.carry_over("a", "b"));
        let to = store.get("b").expect("b");
        let keys: Vec<&str> = to.jira_keys().iter().map(|k| k.as_str()).collect();
        assert_eq!(keys, ["CXMDEV-1"]);
        assert_eq!(to.pull_requests().len(), 1);
        assert_eq!(to.folder(), None);
        let mut to = to.clone();
        assert!(!to.add(jira("CXMDEV-4"), LinkSource::Branch));
        assert!(store.get("a").is_some());
        assert!(!store.carry_over("missing", "c"));
        assert!(store.get("c").is_none());
        assert!(store.retain(|id| id == "b"));
        assert!(store.get("a").is_none());
    }

    #[test]
    fn the_store_round_trips_and_junk_reads_as_empty() {
        let mut store = LinkStore::default();
        {
            let links = store.entry("conv");
            links.add(jira("CXMDEV-1"), LinkSource::Launch);
            links.add(pr("https://github.com/o/r/pull/1"), LinkSource::Claude);
            links.dismiss(&jira("CXMDEV-9"));
            links.set_folder(Some("/x".to_string()));
        }
        let text = store.encode();
        assert!(text.contains(r#""jira": "CXMDEV-1""#));
        assert!(text.contains(r#""source": "claude""#));
        let back = LinkStore::decode(&text);
        assert_eq!(back.encode(), text);
        let links = back.get("conv").expect("conv");
        assert_eq!(links.folder(), Some("/x"));
        for junk in ["{", "[]", r#"{"version":2}"#] {
            assert!(LinkStore::decode(junk).get("conv").is_none(), "{junk}");
        }
        let mixed = r#"{"version":1,"conversations":{"c":{"links":[
            {"value":{"jira":"nope"},"source":"claude"},
            {"value":{"jira":"CXMDEV-5"},"source":"claude"}],"dismissed":[{"pr":"http://x"}],"folder":null}}}"#;
        let decoded = LinkStore::decode(mixed);
        assert_eq!(decoded.get("c").expect("c").jira_keys().len(), 1);
    }

    #[test]
    fn only_trusted_hosts_parse() {
        assert!(PrUrl::parse_with_hosts("https://github.com/o/r/pull/1", &[]).is_some());
        assert!(PrUrl::parse_with_hosts("https://evil.example/o/r/pull/1", &[]).is_none());
        let trusted = vec!["ghe.corp.example".to_string()];
        let parsed = PrUrl::parse_with_hosts("https://GHE.Corp.example/o/r/pull/1", &trusted)
            .expect("trusted host");
        assert_eq!(parsed.url(), "https://ghe.corp.example/o/r/pull/1");
    }

    #[test]
    fn gh_config_hosts_reads_top_level_keys() {
        let text = "github.com:\n    users:\n        x:\n    user: x\n\"ghe.corp.example\":\n# note\n- bad\nbad host:\n";
        assert_eq!(
            gh_config_hosts(text),
            vec!["github.com", "ghe.corp.example"]
        );
    }

    #[test]
    fn a_saved_link_on_an_untrusted_host_is_dropped_alone() {
        let saved = r#"{"version":1,"conversations":{"c":{"links":[
            {"value":{"pr":"https://github.com/o/r/pull/1"},"source":"claude"},
            {"value":{"pr":"https://evil.example/o/r/pull/2"},"source":"claude"},
            {"value":{"jira":"CXMDEV-5"},"source":"claude"}],"dismissed":[],"folder":null}}}"#;
        let decoded = LinkStore::decode(saved);
        let held = decoded.get("c").expect("c");
        assert_eq!(held.pull_requests().len(), 1);
        assert_eq!(held.jira_keys().len(), 1);
    }

    #[test]
    fn jira_key_in_branch_finds_the_issue() {
        let key = |branch: &str| jira_key_in_branch(branch).map(|k| k.as_str().to_string());
        assert_eq!(
            key("feature/CXMDEV-1683-fix-deploy").as_deref(),
            Some("CXMDEV-1683")
        );
        assert_eq!(key("hotfix/cxmdev-12-x").as_deref(), Some("CXMDEV-12"));
        assert_eq!(key("worktree-caddy-no-depends-on"), None);
        assert_eq!(key("fix/UTF-8-names").as_deref(), Some("UTF-8"));
        assert_eq!(key("main"), None);
    }

    #[test]
    fn links_live_under_the_fork_directory() {
        let path = links_path_in(Path::new("/h"));
        assert_eq!(path, Path::new("/h").join("fork").join("links.json"));
    }
}
