use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity};
use paneflow_fork::{JiraKey, LinkSource, LinkStore, LinkValue, PrUrl, links_path_in};

use crate::PaneFlowApp;
use crate::agent_launcher::TerminalAgent;
use crate::app::fork_resume::{FileSnapshot, ForkResume, WriteOrder, read_fork_file};
use crate::app::sidebar::fork_chips::ChipMenu;
use crate::terminal::TerminalView;
use crate::workspace::{Tab, Workspace};

#[derive(Default)]
pub(crate) struct ForkLinks {
    store: LinkStore,
    path: Option<PathBuf>,
    order: Arc<WriteOrder>,
    last_conversation: HashMap<u64, String>,
    pending_launch: HashMap<u64, LinkValue>,
    pub(crate) chip_menu: Option<ChipMenu>,
}

impl ForkLinks {
    pub(crate) fn load(home: Option<&Path>) -> Self {
        let Some(home) = home else {
            return Self::default();
        };
        let path = links_path_in(home);
        Self {
            store: read_fork_file(&path)
                .map(|text| LinkStore::decode(&text))
                .unwrap_or_default(),
            path: Some(path),
            ..Self::default()
        }
    }

    pub(crate) fn store(&self) -> &LinkStore {
        &self.store
    }

    pub(crate) fn store_mut(&mut self) -> &mut LinkStore {
        &mut self.store
    }

    #[allow(
        dead_code,
        reason = "a Claude tab started from an issue holds its link from Task 10"
    )]
    pub(crate) fn hold_launch(&mut self, surface: u64, value: LinkValue) {
        self.pending_launch.insert(surface, value);
    }

    pub(crate) fn note_conversation(&mut self, surface: u64, conversation: Option<&str>) -> bool {
        let Some(id) = conversation else {
            return false;
        };
        let mut changed = false;
        if let Some(value) = self.pending_launch.remove(&surface) {
            changed |= self.store.entry(id).add(value, LinkSource::Launch);
        }
        if let Some(old) = self.last_conversation.get(&surface)
            && old != id
        {
            changed |= self.store.carry_over(old, id);
        }
        self.last_conversation.insert(surface, id.to_string());
        changed
    }

    pub(crate) fn seed(&mut self, surface: u64, conversation: &str) {
        self.last_conversation
            .insert(surface, conversation.to_string());
    }

    pub(crate) fn snapshot(&self) -> Option<FileSnapshot> {
        let path = self.path.clone()?;
        Some(FileSnapshot::issue(path, self.store.encode(), &self.order))
    }
}

pub(crate) struct TabLinks {
    pub conversations: Vec<String>,
    pub jira: Vec<JiraKey>,
    pub prs: Vec<PrUrl>,
}

pub(crate) fn tab_links(store: &LinkStore, conversations: &[String]) -> TabLinks {
    let mut merged = TabLinks {
        conversations: conversations.to_vec(),
        jira: Vec::new(),
        prs: Vec::new(),
    };
    for id in conversations {
        let Some(held) = store.get(id) else {
            continue;
        };
        for key in held.jira_keys() {
            if !merged.jira.contains(key) {
                merged.jira.push(key.clone());
            }
        }
        for url in held.pull_requests() {
            if !merged.prs.contains(url) {
                merged.prs.push(url.clone());
            }
        }
    }
    merged
}

pub(crate) fn claude_conversation(terminal: &Entity<TerminalView>, cx: &App) -> Option<String> {
    let view = terminal.read(cx);
    if view.conversation_agent() != Some(TerminalAgent::ClaudeCode) {
        return None;
    }
    view.agent_session().map(|recorded| recorded.id.clone())
}

fn tab_conversations(tab: &Tab, cx: &App) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for pane in tab.collect_panes() {
        for terminal in pane.read(cx).terminals() {
            if let Some(id) = claude_conversation(terminal, cx)
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
    }
    ids
}

impl PaneFlowApp {
    pub(crate) fn fork_links_note_terminal(
        &mut self,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        let conversation = claude_conversation(terminal, cx);
        let surface = terminal.entity_id().as_u64();
        if self
            .fork_links
            .note_conversation(surface, conversation.as_deref())
        {
            self.fork_persist_links(cx);
            cx.notify();
        }
    }

    pub(crate) fn fork_links_seed(&mut self, cx: &mut Context<Self>) {
        let mut recorded: Vec<String> = Vec::new();
        for workspace in &self.workspaces {
            for pane in workspace.collect_panes() {
                for terminal in pane.read(cx).terminals() {
                    if let Some(id) = claude_conversation(terminal, cx) {
                        self.fork_links.seed(terminal.entity_id().as_u64(), &id);
                        recorded.push(id);
                    }
                }
            }
        }
        if let Some(resume) = cx.try_global::<ForkResume>() {
            recorded.extend(resume.waiting_ids().map(str::to_string));
        }
        let pruned = self
            .fork_links
            .store_mut()
            .retain(|id| recorded.iter().any(|kept| kept == id));
        if pruned {
            self.fork_persist_links(cx);
        }
    }

    pub(crate) fn fork_tab_links(&self, _ws: &Workspace, tab: &Tab, cx: &App) -> TabLinks {
        tab_links(self.fork_links.store(), &tab_conversations(tab, cx))
    }

    #[allow(
        dead_code,
        reason = "the Jira rail finds the tabs of an issue from Task 9"
    )]
    pub(crate) fn fork_tabs_with_jira_key(&self, key: &JiraKey, cx: &App) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        for (ws_idx, ws) in self.workspaces.iter().enumerate() {
            for (tab_idx, tab) in ws.tabs().iter().enumerate() {
                if self.fork_tab_links(ws, tab, cx).jira.contains(key) {
                    found.push((ws_idx, tab_idx));
                }
            }
        }
        found
    }

    pub(crate) fn fork_dismiss_link(
        &mut self,
        conversations: &[String],
        value: &LinkValue,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for id in conversations {
            changed |= self.fork_links.store_mut().entry(id).dismiss(value);
        }
        if changed {
            self.fork_persist_links(cx);
            cx.notify();
        }
    }

    pub(crate) fn fork_persist_links(&self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.fork_links.snapshot() else {
            return;
        };
        cx.background_spawn(smol::unblock(move || {
            if let Err(error) = snapshot.write() {
                log::warn!("paneflow-fork: cannot write links: {error}");
            }
        }))
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paneflow_fork::{JiraKey, LinkSource, LinkValue, PrUrl};

    fn jira(raw: &str) -> LinkValue {
        LinkValue::Jira(JiraKey::parse(raw).expect("key"))
    }

    fn pr(raw: &str) -> LinkValue {
        LinkValue::Pr(PrUrl::parse(raw).expect("pr"))
    }

    fn keys(links: &ForkLinks, id: &str) -> Vec<String> {
        links
            .store()
            .get(id)
            .map(|held| {
                held.jira_keys()
                    .into_iter()
                    .map(|key| key.as_str().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_held_launch_link_lands_on_the_first_conversation_of_its_surface() {
        let mut links = ForkLinks::load(None);
        links.hold_launch(7, jira("CXM-1"));
        assert!(links.note_conversation(7, Some("a")));
        assert_eq!(keys(&links, "a"), vec!["CXM-1"]);
        assert!(links.note_conversation(7, Some("b")));
        links.note_conversation(8, Some("c"));
        assert!(keys(&links, "c").is_empty());
    }

    #[test]
    fn a_new_conversation_in_the_same_surface_carries_the_links_over() {
        let mut links = ForkLinks::load(None);
        links
            .store_mut()
            .entry("a")
            .add(jira("CXM-2"), LinkSource::Claude);
        links.note_conversation(1, Some("a"));
        links.note_conversation(1, Some("b"));
        assert_eq!(keys(&links, "b"), vec!["CXM-2"]);
        links.note_conversation(2, Some("z"));
        assert!(keys(&links, "z").is_empty());
    }

    #[test]
    fn an_ended_conversation_in_between_still_carries_over() {
        let mut links = ForkLinks::load(None);
        links
            .store_mut()
            .entry("a")
            .add(jira("CXM-3"), LinkSource::Claude);
        links.note_conversation(1, Some("a"));
        assert!(!links.note_conversation(1, None));
        links.note_conversation(1, Some("b"));
        assert_eq!(keys(&links, "b"), vec!["CXM-3"]);
    }

    #[test]
    fn seeding_never_carries_over() {
        let mut links = ForkLinks::load(None);
        links
            .store_mut()
            .entry("a")
            .add(jira("CXM-4"), LinkSource::Claude);
        links.seed(1, "a");
        links.seed(1, "b");
        assert!(keys(&links, "b").is_empty());
        links.note_conversation(1, Some("c"));
        assert!(keys(&links, "c").is_empty());
    }

    #[test]
    fn tab_links_merge_conversations_without_duplicates() {
        let mut store = LinkStore::default();
        store.entry("a").add(jira("CXM-1"), LinkSource::Claude);
        store.entry("a").add(jira("CXM-2"), LinkSource::Claude);
        store
            .entry("a")
            .add(pr("https://github.com/o/r/pull/5"), LinkSource::Claude);
        store.entry("b").add(jira("CXM-2"), LinkSource::Claude);
        store.entry("b").add(jira("CXM-3"), LinkSource::Claude);
        store
            .entry("b")
            .add(pr("https://github.com/o/r/pull/5"), LinkSource::Claude);
        let merged = tab_links(
            &store,
            &["a".to_string(), "b".to_string(), "none".to_string()],
        );
        let names: Vec<&str> = merged.jira.iter().map(JiraKey::as_str).collect();
        assert_eq!(names, vec!["CXM-1", "CXM-2", "CXM-3"]);
        assert_eq!(merged.prs.len(), 1);
        assert_eq!(merged.conversations, vec!["a", "b", "none"]);
    }

    #[test]
    fn links_file_round_trips() {
        let home = tempfile::tempdir().expect("home");
        let mut links = ForkLinks::load(Some(home.path()));
        links
            .store_mut()
            .entry("a")
            .add(jira("CXM-9"), LinkSource::Launch);
        assert!(links.snapshot().expect("snapshot").write().expect("write"));
        let again = ForkLinks::load(Some(home.path()));
        assert_eq!(keys(&again, "a"), vec!["CXM-9"]);
    }
}
