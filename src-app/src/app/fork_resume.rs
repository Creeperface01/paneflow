use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gpui::{App, AppContext as _, Context, Entity, Global};
use paneflow_config::schema::AgentSessionRef;
use paneflow_fork::Dot;

use crate::PaneFlowApp;
use crate::agent_launcher::TerminalAgent;
use crate::ai_types::{AgentSession, AgentState};
use crate::app::ipc_handler::find_terminal_by_surface_id;
use crate::terminal::TerminalView;
use crate::terminal::view::conversation::ConversationBanner;
use crate::workspace::Workspace;

const WAITING_FILE_CAP: u64 = 1024 * 1024;

pub(crate) const FORK_WAITING_KEY_BAND: u32 = 0x4000_0000;

#[derive(Default)]
struct WriteOrder {
    issued: AtomicU64,
    writing: Mutex<()>,
}

pub(crate) struct WaitingSnapshot {
    path: PathBuf,
    text: String,
    generation: u64,
    order: Arc<WriteOrder>,
}

impl WaitingSnapshot {
    pub(crate) fn write(&self) -> io::Result<bool> {
        let _writing = self
            .order
            .writing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.order.issued.load(Ordering::SeqCst) != self.generation {
            return Ok(false);
        }
        paneflow_home::write_atomically(&self.path, self.text.as_bytes())?;
        Ok(true)
    }
}

fn same_conversation(one: &AgentSessionRef, other: &AgentSessionRef) -> bool {
    one.runtime == other.runtime
        && one.id == other.id
        && (!one.continues_latest() || one.cwd == other.cwd)
}

#[derive(Default)]
pub(crate) struct ForkResume {
    waiting: Vec<AgentSessionRef>,
    parked: HashMap<u64, AgentSessionRef>,
    path: Option<PathBuf>,
    last_dots: HashMap<String, Dot>,
    remembered: HashMap<u64, AgentSessionRef>,
    order: Arc<WriteOrder>,
}

impl Global for ForkResume {}

impl ForkResume {
    pub(crate) fn load(home: Option<&Path>) -> Self {
        let Some(home) = home else {
            return Self::default();
        };
        let path = waiting_path_in(home);
        Self {
            waiting: read_waiting(&path),
            last_dots: paneflow_fork::read_last_dots(&paneflow_fork::last_dots_path_in(home)),
            path: Some(path),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn waiting_on(waiting: &[AgentSessionRef]) -> Self {
        Self {
            waiting: waiting.to_vec(),
            ..Self::default()
        }
    }

    pub(crate) fn is_waiting(&self, recorded: &AgentSessionRef) -> bool {
        self.waiting
            .iter()
            .any(|listed| same_conversation(listed, recorded))
    }

    pub(crate) fn park(&mut self, surface: u64, recorded: AgentSessionRef) -> bool {
        let new = !self.is_waiting(&recorded);
        if new {
            self.waiting.push(recorded.clone());
        }
        self.parked.insert(surface, recorded);
        new
    }

    pub(crate) fn take_shown(&mut self, shown: impl Fn(u64) -> bool) -> Vec<u64> {
        let mut released: Vec<u64> = self
            .parked
            .extract_if(|surface, _| shown(*surface))
            .map(|(surface, _)| surface)
            .collect();
        released.sort_unstable();
        released
    }

    pub(crate) fn resumed(&mut self, recorded: &AgentSessionRef) -> bool {
        let before = self.waiting.len();
        self.waiting
            .retain(|waiting| !same_conversation(waiting, recorded));
        self.waiting.len() != before
    }

    pub(crate) fn drop_gone(&mut self, alive: impl Fn(u64) -> bool) -> bool {
        let gone: Vec<AgentSessionRef> = self
            .parked
            .extract_if(|surface, _| !alive(*surface))
            .map(|(_, recorded)| recorded)
            .collect();
        let before = self.waiting.len();
        let parked = &self.parked;
        self.waiting.retain(|waiting| {
            let same = |recorded: &AgentSessionRef| same_conversation(waiting, recorded);
            !gone.iter().any(same) || parked.values().any(same)
        });
        self.waiting.len() != before
    }

    pub(crate) fn retain_recorded(&mut self, recorded: &[AgentSessionRef]) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|waiting| {
            recorded
                .iter()
                .any(|recorded| same_conversation(waiting, recorded))
        });
        self.waiting.len() != before
    }

    pub(crate) fn agent_session_changed(
        &mut self,
        recorded: Option<&AgentSessionRef>,
        live: bool,
    ) -> bool {
        live && recorded.is_some_and(|recorded| self.resumed(recorded))
    }

    pub(crate) fn last_dot(&self, id: &str) -> Option<Dot> {
        self.last_dots.get(id).copied()
    }

    pub(crate) fn snapshot(&self) -> Option<WaitingSnapshot> {
        let path = self.path.clone()?;
        Some(WaitingSnapshot {
            path,
            text: encode_waiting(&self.waiting),
            generation: self.order.issued.fetch_add(1, Ordering::SeqCst) + 1,
            order: Arc::clone(&self.order),
        })
    }
}

pub(crate) fn fork_waiting_key(surface_id: u64) -> u32 {
    FORK_WAITING_KEY_BAND | (surface_id as u32 & !FORK_WAITING_KEY_BAND)
}

pub(crate) fn remembered_session(
    recorded: &AgentSessionRef,
    dot: Option<Dot>,
    surface_id: u64,
) -> Option<AgentSession> {
    (TerminalAgent::from_runtime_id(&recorded.runtime) == Some(TerminalAgent::ClaudeCode)).then(
        || {
            let mut session = AgentSession::new(TerminalAgent::ClaudeCode, AgentState::Finished);
            session.surface_id = Some(surface_id);
            session.fork_dot = Some(dot.unwrap_or(Dot::New));
            session.fork_remembered = true;
            session
        },
    )
}

fn shadowed_by_live(ws: &Workspace, remembered: &AgentSession) -> bool {
    ws.agent_sessions
        .values()
        .any(|live| live.surface_id == remembered.surface_id)
}

pub(crate) fn keyed_sidebar_sessions(ws: &Workspace) -> impl Iterator<Item = (u32, &AgentSession)> {
    ws.agent_sessions
        .iter()
        .map(|(key, session)| (*key, session))
        .chain(
            ws.fork_waiting
                .iter()
                .filter(move |(_, remembered)| !shadowed_by_live(ws, remembered))
                .map(|(key, session)| (*key, session)),
        )
}

pub(crate) fn sidebar_sessions(ws: &Workspace) -> impl Iterator<Item = &AgentSession> {
    keyed_sidebar_sessions(ws).map(|(_, session)| session)
}

pub(crate) fn has_sidebar_sessions(ws: &Workspace) -> bool {
    keyed_sidebar_sessions(ws).next().is_some()
}

pub(crate) fn sidebar_session(ws: &Workspace, key: u32) -> Option<&AgentSession> {
    ws.agent_sessions.get(&key).or_else(|| {
        ws.fork_waiting
            .get(&key)
            .filter(|remembered| !shadowed_by_live(ws, remembered))
    })
}

pub(crate) fn is_remembered_candidate(
    workspaces: &[Workspace],
    candidate: &crate::app::sidebar::agents::AgentCandidate,
) -> bool {
    workspaces
        .get(candidate.workspace_idx)
        .and_then(|workspace| sidebar_session(workspace, candidate.session_key))
        .is_some_and(|session| session.fork_remembered)
}

pub(crate) fn remember_parked(workspaces: &mut [Workspace], surface: u64, cx: &mut App) -> bool {
    let Some((recorded, dot)) = cx.try_global::<ForkResume>().and_then(|resume| {
        let recorded = resume.parked.get(&surface)?;
        Some((recorded.clone(), resume.last_dot(&recorded.id)))
    }) else {
        return false;
    };
    let Some(session) = remembered_session(&recorded, dot, surface) else {
        return false;
    };
    let Some(workspace) = workspaces.iter_mut().find(|workspace| {
        find_terminal_by_surface_id(std::slice::from_ref(*workspace), surface, cx).is_some()
    }) else {
        return false;
    };
    workspace
        .fork_waiting
        .insert(fork_waiting_key(surface), session);
    cx.global_mut::<ForkResume>()
        .remembered
        .insert(surface, recorded);
    true
}

fn remembered_stands(
    workspace: &Workspace,
    live: &HashSet<u64>,
    surface: u64,
    recorded: &HashMap<u64, AgentSessionRef>,
    cx: &App,
) -> bool {
    if live.contains(&surface) {
        return false;
    }
    let Some(terminal) = find_terminal_by_surface_id(std::slice::from_ref(workspace), surface, cx)
    else {
        return false;
    };
    let view = terminal.read(cx);
    !matches!(
        view.conversation_banner(),
        Some(
            ConversationBanner::ResumeFailed { .. }
                | ConversationBanner::FolderMissing { .. }
                | ConversationBanner::OfferResume
        )
    ) && recorded
        .get(&surface)
        .is_some_and(|recorded| view.agent_session() == Some(recorded))
}

pub(crate) fn forget_ended(
    workspaces: &mut [Workspace],
    recorded: &HashMap<u64, AgentSessionRef>,
    cx: &App,
) -> Vec<u64> {
    let mut ended = Vec::new();
    for workspace in workspaces {
        if workspace.fork_waiting.is_empty() {
            continue;
        }
        let live: HashSet<u64> = workspace
            .agent_sessions
            .values()
            .filter_map(|session| session.surface_id)
            .collect();
        let over: Vec<(u32, u64)> = workspace
            .fork_waiting
            .iter()
            .filter_map(|(key, session)| {
                let surface = session.surface_id?;
                (!remembered_stands(workspace, &live, surface, recorded, cx))
                    .then_some((*key, surface))
            })
            .collect();
        for (key, surface) in over {
            workspace.fork_waiting.remove(&key);
            ended.push(surface);
        }
    }
    ended
}

pub(crate) fn waiting_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("waiting.json")
}

pub(crate) fn read_waiting(path: &Path) -> Vec<AgentSessionRef> {
    let text = match paneflow_home::read_regular_string_capped(path, WAITING_FILE_CAP) {
        Ok(text) => text,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("paneflow-fork: cannot read {}: {error}", path.display());
            }
            return Vec::new();
        }
    };
    serde_json::from_str(&text).unwrap_or_else(|error| {
        log::warn!("paneflow-fork: ignoring {}: {error}", path.display());
        Vec::new()
    })
}

pub(crate) fn encode_waiting(waiting: &[AgentSessionRef]) -> String {
    serde_json::to_string_pretty(waiting).unwrap_or_else(|_| "[]".to_string())
}

pub(crate) fn is_waiting(recorded: Option<&AgentSessionRef>, cx: &App) -> bool {
    recorded.is_some_and(|recorded| {
        cx.try_global::<ForkResume>()
            .is_some_and(|resume| resume.is_waiting(recorded))
    })
}

pub(crate) fn parkable_conversation(view: &TerminalView) -> Option<AgentSessionRef> {
    if view.conversation_is_live() || view.terminal.input_sent() {
        return None;
    }
    view.agent_session().cloned()
}

pub(crate) fn agent_session_changed(terminal: &Entity<TerminalView>, cx: &mut App) {
    let view = terminal.read(cx);
    let (recorded, live) = (view.agent_session().cloned(), view.conversation_is_live());
    if live
        && is_waiting(recorded.as_ref(), cx)
        && cx
            .global_mut::<ForkResume>()
            .agent_session_changed(recorded.as_ref(), live)
    {
        persist_waiting(cx);
    }
}

fn visit_surfaces(
    workspaces: &[Workspace],
    shown: Option<usize>,
    cx: &App,
    mut visit: impl FnMut(u64, bool),
) {
    for (ws_idx, ws) in workspaces.iter().enumerate() {
        let active_tab = ws.active_tab_idx();
        for (tab_idx, tab) in ws.tabs().iter().enumerate() {
            let tab_shown = shown == Some(ws_idx) && tab_idx == active_tab;
            for pane_entity in tab.collect_panes() {
                let pane = pane_entity.read(cx);
                let pane_shown = tab_shown || pane.detached.is_some();
                for terminal in pane.terminals() {
                    visit(terminal.entity_id().as_u64(), pane_shown);
                }
            }
        }
    }
}

pub(crate) fn tab_is_shown(
    workspaces: &[Workspace],
    shown: Option<usize>,
    surface: u64,
    cx: &App,
) -> bool {
    let mut is_shown = false;
    visit_surfaces(workspaces, shown, cx, |visited, pane_shown| {
        is_shown |= visited == surface && pane_shown;
    });
    is_shown
}

fn persist_waiting(cx: &mut App) {
    let Some(snapshot) = cx.try_global::<ForkResume>().and_then(ForkResume::snapshot) else {
        return;
    };
    cx.background_spawn(smol::unblock(move || {
        if let Err(error) = snapshot.write() {
            log::warn!(
                "paneflow-fork: cannot save {}: {error}",
                snapshot.path.display()
            );
        }
    }))
    .detach();
}

fn own_agent_runs(view: &TerminalView, host_agent: Option<TerminalAgent>) -> bool {
    view.conversation_is_live()
        || host_agent.is_some()
        || (view.terminal.agent_confirmed && view.terminal.detected_agent.is_some())
}

pub(crate) fn hold_conversation(
    workspaces: &[Workspace],
    shown: Option<usize>,
    surface: u64,
    terminal: &Entity<TerminalView>,
    host_agent: Option<TerminalAgent>,
    cx: &mut App,
) -> bool {
    if !cx.has_global::<ForkResume>() {
        return false;
    }
    if own_agent_runs(terminal.read(cx), host_agent) {
        take_off_the_list(terminal, cx);
        terminal.update(cx, |view, _| view.drop_conversation_restore());
        return true;
    }
    if tab_is_shown(workspaces, shown, surface, cx) {
        return false;
    }
    let Some(recorded) = parkable_conversation(terminal.read(cx)) else {
        return false;
    };
    if let Some(location) = live_twin_location(workspaces, surface, &recorded, cx) {
        take_off_the_list(terminal, cx);
        terminal.update(cx, |view, cx| {
            view.mark_conversation_live_owner(location, cx)
        });
        return true;
    }
    if cx.global_mut::<ForkResume>().park(surface, recorded) {
        persist_waiting(cx);
    }
    true
}

fn live_twin_location(
    workspaces: &[Workspace],
    surface: u64,
    recorded: &AgentSessionRef,
    cx: &App,
) -> Option<String> {
    workspaces.iter().find_map(|workspace| {
        workspace
            .collect_panes()
            .iter()
            .position(|pane| {
                pane.read(cx).terminals().any(|terminal| {
                    let view = terminal.read(cx);
                    terminal.entity_id().as_u64() != surface
                        && view.conversation_is_live()
                        && view
                            .agent_session()
                            .is_some_and(|live| same_conversation(live, recorded))
                })
            })
            .map(|index| format!("pane {} of {}", index + 1, workspace.title))
    })
}

fn take_off_the_list(terminal: &Entity<TerminalView>, cx: &mut App) -> bool {
    let Some(recorded) = terminal.read(cx).agent_session().cloned() else {
        return false;
    };
    unlist(&recorded, cx)
}

fn unlist(recorded: &AgentSessionRef, cx: &mut App) -> bool {
    let removed = is_waiting(Some(recorded), cx) && cx.global_mut::<ForkResume>().resumed(recorded);
    if removed {
        persist_waiting(cx);
    }
    removed
}

pub(crate) fn rearms_on_reattach(view: &TerminalView, cx: &mut App) -> bool {
    let Some(recorded) = view.agent_session().cloned() else {
        return false;
    };
    if !is_waiting(Some(&recorded), cx) {
        return false;
    }
    if view.terminal.detected_agent.is_none() {
        return true;
    }
    unlist(&recorded, cx);
    false
}

impl PaneFlowApp {
    pub(crate) fn fork_hold_conversation(
        &mut self,
        surface: u64,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) -> bool {
        let host_agent = crate::app::host_agents::host_observed_agent(
            self.host_agents.row(&terminal.read(cx).terminal.session_id),
        );
        let held = hold_conversation(
            &self.workspaces,
            self.shown_workspace_idx(),
            surface,
            terminal,
            host_agent,
            cx,
        );
        if held && remember_parked(&mut self.workspaces, surface, cx) {
            cx.notify();
        }
        held
    }

    fn fork_forget_ended(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(resume) = cx.try_global::<ForkResume>() else {
            return false;
        };
        let ended = forget_ended(&mut self.workspaces, &resume.remembered, cx);
        if ended.is_empty() {
            return false;
        }
        let resume = cx.global_mut::<ForkResume>();
        for surface in &ended {
            resume.remembered.remove(surface);
        }
        true
    }

    pub(crate) fn fork_conversation_resumed(
        &mut self,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        if take_off_the_list(terminal, cx) {
            cx.notify();
        }
    }

    pub(crate) fn fork_agent_session_changed(
        &mut self,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        agent_session_changed(terminal, cx);
    }

    pub(crate) fn fork_release_shown(&mut self, cx: &mut Context<Self>) {
        let Some(resume) = cx.try_global::<ForkResume>() else {
            return;
        };
        let remembering = self
            .workspaces
            .iter()
            .any(|workspace| !workspace.fork_waiting.is_empty());
        if resume.parked.is_empty() && !remembering {
            return;
        }
        if remembering && self.fork_forget_ended(cx) {
            cx.notify();
        }
        let Some(resume) = cx.try_global::<ForkResume>() else {
            return;
        };
        if resume.parked.is_empty() {
            return;
        }
        let mut alive = HashSet::new();
        let mut visible = HashSet::new();
        visit_surfaces(
            &self.workspaces,
            self.shown_workspace_idx(),
            cx,
            |surface, shown| {
                if resume.parked.contains_key(&surface) {
                    alive.insert(surface);
                    if shown {
                        visible.insert(surface);
                    }
                }
            },
        );
        if alive.len() == resume.parked.len() && visible.is_empty() {
            return;
        }
        let resume = cx.global_mut::<ForkResume>();
        let dropped = resume.drop_gone(|surface| alive.contains(&surface));
        let released = resume.take_shown(|surface| visible.contains(&surface));
        if dropped {
            persist_waiting(cx);
        }
        if released.is_empty() {
            return;
        }
        for surface in released {
            self.conversation_restore.enqueue(surface);
        }
        let app = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| app.drain_conversation_restore(cx));
        });
    }

    pub(crate) fn fork_prune_waiting(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<ForkResume>() {
            return;
        }
        let mut recorded = Vec::new();
        for workspace in &self.workspaces {
            for pane in workspace.collect_panes() {
                for terminal in pane.read(cx).terminals() {
                    let view = terminal.read(cx);
                    if view.conversation_restore_pending()
                        && let Some(conversation) = view.agent_session()
                    {
                        recorded.push(conversation.clone());
                    }
                }
            }
        }
        if cx.global_mut::<ForkResume>().retain_recorded(&recorded) {
            persist_waiting(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, VisualTestContext};

    use super::*;
    use crate::app::detached_panes::DetachedPanePlacement;
    use crate::layout::{LayoutTree, SplitDirection};
    use crate::pane::{Pane, PaneSurface};
    use crate::terminal::TerminalEvent;
    use crate::terminal::view::conversation::{AgentSessionSignal, ConversationBanner};
    use crate::workspace::Tab;

    const FIRST_ID: &str = "3922faec-860a-47b1-8f2d-e6b9488c467c";
    const SECOND_ID: &str = "8b0c4f6e-2d1a-4f3b-9c7e-5a6d7e8f9a0b";
    const THIRD_ID: &str = "5d1e9a2b-7c4f-4e8a-b3d6-0f1a2b3c4d5e";
    const FOURTH_ID: &str = "c2a7e1d4-9b3f-4a6e-8d5c-1f2e3a4b5c6d";

    fn claude(id: &str) -> AgentSessionRef {
        AgentSessionRef {
            runtime: "com.anthropic.claude-code".to_string(),
            id: id.to_string(),
            cwd: Some("/repo".to_string()),
        }
    }

    fn claude_in(id: &str, cwd: &str) -> AgentSessionRef {
        AgentSessionRef {
            cwd: Some(cwd.to_string()),
            ..claude(id)
        }
    }

    fn fx(cwd: &str) -> AgentSessionRef {
        AgentSessionRef {
            runtime: "sh.fx.cli".to_string(),
            id: String::new(),
            cwd: Some(cwd.to_string()),
        }
    }

    fn home_waiting_on(waiting: &[AgentSessionRef]) -> tempfile::TempDir {
        let home = tempfile::tempdir().expect("home");
        paneflow_home::write_atomically(
            &waiting_path_in(home.path()),
            encode_waiting(waiting).as_bytes(),
        )
        .expect("waiting.json");
        home
    }

    #[test]
    fn waiting_file_round_trips() {
        let waiting = vec![claude(FIRST_ID), fx("/repo")];
        let home = home_waiting_on(&waiting);
        let path = waiting_path_in(home.path());
        assert_eq!(path, home.path().join("fork").join("waiting.json"));
        assert_eq!(read_waiting(&path), waiting);

        let dots = paneflow_fork::LastDots::new();
        dots.note(FIRST_ID, Dot::Waiting, 1);
        paneflow_fork::write_last_dots(&paneflow_fork::last_dots_path_in(home.path()), &dots)
            .expect("last-dots.json");
        let resume = ForkResume::load(Some(home.path()));
        assert!(resume.is_waiting(&waiting[0]));
        assert!(resume.is_waiting(&waiting[1]));
        assert!(!resume.is_waiting(&claude(SECOND_ID)));
        assert_eq!(resume.last_dot(FIRST_ID), Some(Dot::Waiting));
        assert_eq!(resume.last_dot(SECOND_ID), None);
    }

    #[test]
    fn a_missing_or_corrupt_waiting_file_reads_as_empty() {
        let home = tempfile::tempdir().expect("home");
        let path = waiting_path_in(home.path());
        assert!(read_waiting(&path).is_empty());
        std::fs::create_dir_all(path.parent().expect("fork dir")).expect("fork dir");
        for corrupt in [
            "",
            "not json",
            r#"{"runtime":"com.anthropic.claude-code","id":"a"}"#,
            r#"[{"id":"a"}]"#,
        ] {
            std::fs::write(&path, corrupt).expect("corrupt file");
            assert!(read_waiting(&path).is_empty(), "{corrupt:?}");
        }
        assert!(!ForkResume::load(Some(home.path())).is_waiting(&claude("a")));
        assert!(
            ForkResume::load(None).snapshot().is_none(),
            "no home, no file"
        );
    }

    #[test]
    fn parking_records_the_conversation_once() {
        let mut resume = ForkResume::load(None);
        let first = claude(FIRST_ID);
        assert!(resume.park(1, first.clone()));
        assert!(!resume.park(1, first.clone()));
        assert!(
            !resume.park(2, first.clone()),
            "a second pane of the same conversation adds nothing to the file"
        );
        assert!(resume.is_waiting(&first));
        assert_eq!(resume.waiting, vec![first]);
    }

    #[test]
    fn a_shown_surface_is_released_but_stays_waiting_until_resumed() {
        let mut resume = ForkResume::load(None);
        let (first, second, third) = (claude(FIRST_ID), claude(SECOND_ID), claude(THIRD_ID));
        resume.park(3, third.clone());
        resume.park(1, first.clone());
        resume.park(2, second.clone());
        assert_eq!(resume.take_shown(|surface| surface != 2), vec![1, 3]);
        assert!(resume.take_shown(|surface| surface != 2).is_empty());
        assert!(resume.is_waiting(&first));
        assert!(resume.is_waiting(&third));
        assert_eq!(resume.take_shown(|_| true), vec![2]);
        assert!(resume.resumed(&first));
        assert!(!resume.is_waiting(&first));
        assert!(resume.is_waiting(&second));
    }

    #[test]
    fn resuming_forgets_the_conversation() {
        let (first, second) = (claude(FIRST_ID), claude(SECOND_ID));
        let home = home_waiting_on(&[first.clone(), second.clone()]);
        let mut resume = ForkResume::load(Some(home.path()));
        assert!(resume.resumed(&first));
        assert!(!resume.resumed(&first));
        assert!(!resume.is_waiting(&first));
        let snapshot = resume.snapshot().expect("a home has a file");
        assert!(snapshot.write().expect("write"));
        assert_eq!(read_waiting(&waiting_path_in(home.path())), vec![second]);
    }

    #[test]
    fn a_surface_that_is_gone_drops_its_conversation() {
        let mut resume = ForkResume::load(None);
        let (first, second) = (claude(FIRST_ID), claude(SECOND_ID));
        resume.park(1, first.clone());
        resume.park(2, second.clone());
        resume.park(3, second.clone());
        assert!(resume.drop_gone(|surface| surface != 1));
        assert!(!resume.is_waiting(&first));
        assert!(
            !resume.drop_gone(|surface| surface != 2),
            "surface 3 still waits on the same conversation"
        );
        assert!(resume.is_waiting(&second));
        assert!(resume.drop_gone(|_| false));
        assert!(!resume.is_waiting(&second));
        assert!(resume.take_shown(|_| true).is_empty());
    }

    #[test]
    fn startup_keeps_only_conversations_a_restored_pane_still_records() {
        let (first, second, third) = (claude(FIRST_ID), claude(SECOND_ID), fx("/repo"));
        let home = home_waiting_on(&[first.clone(), second.clone(), third.clone()]);
        let mut resume = ForkResume::load(Some(home.path()));
        assert!(resume.retain_recorded(&[second.clone(), claude(THIRD_ID)]));
        assert_eq!(resume.waiting, vec![second.clone()]);
        assert!(!resume.retain_recorded(std::slice::from_ref(&second)));
        assert!(!resume.is_waiting(&first));
        assert!(!resume.is_waiting(&third));
    }

    #[test]
    fn an_older_snapshot_never_overwrites_a_newer_one() {
        let home = tempfile::tempdir().expect("home");
        let mut resume = ForkResume::load(Some(home.path()));
        let (first, second) = (claude(FIRST_ID), claude(SECOND_ID));
        resume.park(1, first.clone());
        let older = resume.snapshot().expect("older");
        resume.park(2, second.clone());
        let newer = resume.snapshot().expect("newer");
        assert!(newer.write().expect("newer write"));
        assert!(!older.write().expect("older write"));
        assert_eq!(
            read_waiting(&waiting_path_in(home.path())),
            vec![first, second]
        );
    }

    #[test]
    fn the_list_knows_a_conversation_by_runtime_and_id_whatever_its_folder() {
        let (listed, elsewhere) = (claude(FIRST_ID), claude_in(FIRST_ID, "/elsewhere"));
        let mut resume = ForkResume::waiting_on(std::slice::from_ref(&listed));
        assert!(resume.is_waiting(&elsewhere));
        assert!(
            !resume.park(2, elsewhere.clone()),
            "the same conversation is listed once"
        );
        assert_eq!(
            resume.waiting,
            vec![listed.clone()],
            "the list keeps the full ref it was given"
        );
        assert!(!resume.retain_recorded(std::slice::from_ref(&elsewhere)));
        resume.park(1, listed.clone());
        assert!(
            !resume.drop_gone(|surface| surface != 1),
            "surface 2 still waits on the same conversation from another folder"
        );
        assert!(
            resume.agent_session_changed(Some(&elsewhere), true),
            "a live start from another folder takes it off the list"
        );
        assert!(!resume.is_waiting(&listed));

        let codex = AgentSessionRef {
            runtime: "com.openai.codex".to_string(),
            ..claude(FIRST_ID)
        };
        let resume = ForkResume::waiting_on(std::slice::from_ref(&listed));
        assert!(
            !resume.is_waiting(&codex),
            "another runtime is another conversation"
        );
        assert!(!resume.is_waiting(&claude(SECOND_ID)));

        let mut continuing = ForkResume::waiting_on(&[fx("/repo")]);
        assert!(continuing.is_waiting(&fx("/repo")));
        assert!(
            !continuing.is_waiting(&fx("/other")),
            "a conversation without an id belongs to its folder"
        );
        assert!(!continuing.resumed(&fx("/other")));
        assert!(continuing.resumed(&fx("/repo")));
    }

    #[gpui::test]
    fn taking_a_conversation_off_the_list_says_whether_it_was_listed(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (listed, unlisted) = (terminal(cx), terminal(cx));
        listed.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        unlisted.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(SECOND_ID)), true);
        });
        assert!(
            !cx.update(|_, cx| take_off_the_list(&listed, cx)),
            "without the fork's list nothing is taken off"
        );

        cx.update(|_, cx| cx.set_global(ForkResume::waiting_on(&[claude(FIRST_ID)])));
        assert!(!cx.update(|_, cx| take_off_the_list(&unlisted, cx)));
        assert!(cx.update(|_, cx| take_off_the_list(&listed, cx)));
        assert!(
            !cx.update(|_, cx| take_off_the_list(&listed, cx)),
            "a conversation already taken off is not taken off again"
        );
    }

    #[gpui::test]
    fn tab_is_shown_follows_the_active_tab_of_the_shown_workspace(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (front, behind, other_tab, other_workspace) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        let stacked = cx.new(|cx| Pane::new(behind.clone(), 1, cx));
        stacked.update(cx, |pane, cx| {
            pane.push_surface(PaneSurface::Terminal(front.clone()), cx);
        });
        let second_tab_pane = cx.new(|cx| Pane::new(other_tab.clone(), 1, cx));
        let second_workspace_pane = cx.new(|cx| Pane::new(other_workspace.clone(), 2, cx));
        let mut first = Workspace::with_id(1, "first", stacked.clone());
        assert!(first.open_tab(Tab::new("second", Some(LayoutTree::Leaf(second_tab_pane)))));
        first.set_active_tab(0);
        let mut workspaces = vec![
            first,
            Workspace::with_id(2, "second", second_workspace_pane.clone()),
        ];
        let surfaces =
            [&front, &behind, &other_tab, &other_workspace].map(|view| view.entity_id().as_u64());
        let shown = |workspaces: &[Workspace], idx: Option<usize>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| surfaces.map(|surface| tab_is_shown(workspaces, idx, surface, cx)))
        };

        assert_eq!(
            shown(&workspaces, Some(0), cx),
            [true, true, false, false],
            "both stacked surfaces of the shown tab count as shown"
        );
        assert_eq!(shown(&workspaces, Some(1), cx), [false, false, false, true]);
        assert_eq!(shown(&workspaces, None, cx), [false; 4]);

        workspaces[0].set_active_tab(1);
        assert_eq!(shown(&workspaces, Some(0), cx), [false, false, true, false]);

        let window = cx.update(|window, _| window.window_handle());
        second_workspace_pane.update(cx, |pane, _| {
            pane.detached = Some(DetachedPanePlacement {
                window,
                bounds: Bounds::default(),
            });
        });
        assert_eq!(
            shown(&workspaces, Some(0), cx),
            [false, false, true, true],
            "a detached pane counts as shown"
        );
        assert!(!cx.update(|_, cx| tab_is_shown(&workspaces, Some(0), u64::MAX, cx)));
    }

    #[gpui::test]
    fn a_pane_hidden_by_zoom_counts_as_shown_with_its_tab(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (zoomed, hidden, other_tab) = (terminal(cx), terminal(cx), terminal(cx));
        let zoomed_pane = cx.new(|cx| Pane::new(zoomed.clone(), 1, cx));
        let hidden_pane = cx.new(|cx| Pane::new(hidden.clone(), 1, cx));
        let other_tab_pane = cx.new(|cx| Pane::new(other_tab.clone(), 1, cx));
        let mut full_layout = LayoutTree::Leaf(zoomed_pane.clone());
        full_layout.split_first_leaf(SplitDirection::Horizontal, hidden_pane);
        let mut workspace = Workspace::with_id(1, "first", zoomed_pane);
        workspace.active_tab_mut().saved_layout = Some(full_layout);
        assert!(workspace.active_tab().is_zoomed());
        assert!(workspace.open_tab(Tab::new("other", Some(LayoutTree::Leaf(other_tab_pane)))));
        workspace.set_active_tab(0);
        let workspaces = vec![workspace];
        let surfaces = [&zoomed, &hidden, &other_tab].map(|view| view.entity_id().as_u64());
        let shown = |idx: Option<usize>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| surfaces.map(|surface| tab_is_shown(&workspaces, idx, surface, cx)))
        };

        assert_eq!(
            shown(Some(0), cx),
            [true, true, false],
            "a pane behind the zoomed one opens with its tab"
        );
        assert_eq!(shown(None, cx), [false; 3]);
    }

    #[test]
    fn a_live_start_of_a_waiting_conversation_takes_it_off_the_list() {
        let mut resume = ForkResume::load(None);
        let (first, second) = (claude(FIRST_ID), claude(SECOND_ID));
        resume.park(1, first.clone());
        resume.park(2, second.clone());
        assert!(
            !resume.agent_session_changed(Some(&first), false),
            "recording a conversation is not running it"
        );
        assert!(resume.is_waiting(&first));
        assert!(!resume.agent_session_changed(None, true));
        assert!(resume.agent_session_changed(Some(&first), true));
        assert!(!resume.is_waiting(&first));
        assert!(!resume.agent_session_changed(Some(&first), true));
        assert!(resume.is_waiting(&second));
        assert_eq!(
            resume.take_shown(|_| true),
            vec![1, 2],
            "its parked pane stays parked, for the live-owner check to mark"
        );
    }

    #[gpui::test]
    fn only_a_live_start_not_a_restore_takes_a_conversation_off_the_list(
        cx: &mut gpui::TestAppContext,
    ) {
        let waiting = claude(FIRST_ID);
        let mut resume = ForkResume::load(None);
        resume.park(1, waiting.clone());
        cx.update(|cx| cx.set_global(resume));
        let terminal = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| cx.new(|cx| TerminalView::display_only_for_test(1, cx)))
        };
        let (restored, started) = (terminal(cx), terminal(cx));
        let _subscriptions = [&restored, &started].map(|view| {
            cx.update(|cx| {
                cx.subscribe(view, |view, event: &TerminalEvent, cx| {
                    if matches!(event, TerminalEvent::AgentSessionChanged) {
                        agent_session_changed(&view, cx);
                    }
                })
            })
        });
        let still_waiting =
            |cx: &mut gpui::TestAppContext| cx.update(|cx| is_waiting(Some(&waiting), cx));

        restored.update(cx, |view, _| {
            view.restore_agent_session(Some(waiting.clone()), true);
        });
        cx.run_until_parked();
        assert!(still_waiting(cx), "a restore records it without running it");

        started.update(cx, |view, cx| {
            view.apply_agent_session_signal(
                AgentSessionSignal::Started {
                    runtime: "com.anthropic.claude-code",
                    id: FIRST_ID,
                    cwd: Some("/repo"),
                    has_transcript: true,
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert!(!still_waiting(cx), "another pane runs it live");
    }

    #[gpui::test]
    fn a_live_or_typed_into_pane_is_never_parked(cx: &mut gpui::TestAppContext) {
        let recorded = claude(FIRST_ID);
        let terminal = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| cx.new(|cx| TerminalView::display_only_for_test(1, cx)))
        };
        let (settling, typed_into, running) = (terminal(cx), terminal(cx), terminal(cx));
        for view in [&settling, &typed_into, &running] {
            view.update(cx, |view, _| {
                view.restore_agent_session(Some(recorded.clone()), true);
            });
        }
        typed_into.update(cx, |view, _| {
            view.terminal.write_to_pty(b"claude".to_vec());
        });
        running.update(cx, |view, cx| {
            view.apply_agent_session_signal(
                AgentSessionSignal::Started {
                    runtime: "com.anthropic.claude-code",
                    id: SECOND_ID,
                    cwd: Some("/repo"),
                    has_transcript: true,
                },
                cx,
            );
        });
        cx.update(|cx| {
            assert_eq!(
                parkable_conversation(settling.read(cx)),
                Some(recorded.clone())
            );
            assert_eq!(
                parkable_conversation(typed_into.read(cx)),
                None,
                "typed input turns the resume into an offer, so nothing waits"
            );
            assert_eq!(
                parkable_conversation(running.read(cx)),
                None,
                "a conversation that runs live is never listed"
            );
        });
    }

    fn start_live(view: &Entity<TerminalView>, id: &str, cx: &mut VisualTestContext) {
        start_live_in(view, id, "/repo", cx);
    }

    fn start_live_in(view: &Entity<TerminalView>, id: &str, cwd: &str, cx: &mut VisualTestContext) {
        view.update(cx, |view, cx| {
            view.apply_agent_session_signal(
                AgentSessionSignal::Started {
                    runtime: "com.anthropic.claude-code",
                    id,
                    cwd: Some(cwd),
                    has_transcript: true,
                },
                cx,
            );
        });
    }

    fn two_tab_workspace(
        shown_tab: [&Entity<TerminalView>; 2],
        hidden_tab: [&Entity<TerminalView>; 2],
        cx: &mut VisualTestContext,
    ) -> Vec<Workspace> {
        let stacked = |[behind, front]: [&Entity<TerminalView>; 2], cx: &mut VisualTestContext| {
            let pane = cx.new(|cx| Pane::new(behind.clone(), 1, cx));
            pane.update(cx, |pane, cx| {
                pane.push_surface(PaneSurface::Terminal(front.clone()), cx);
            });
            pane
        };
        let shown_pane = stacked(shown_tab, cx);
        let hidden_pane = stacked(hidden_tab, cx);
        let mut workspace = Workspace::with_id(1, "first", shown_pane);
        assert!(workspace.open_tab(Tab::new("hidden", Some(LayoutTree::Leaf(hidden_pane)))));
        workspace.set_active_tab(0);
        vec![workspace]
    }

    #[gpui::test]
    fn a_conversation_live_in_another_view_is_never_listed(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|_, cx| cx.set_global(ForkResume::load(None)));
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (live_twin, idle_twin, hidden, hidden_other) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        let (first, second) = (claude(FIRST_ID), claude(SECOND_ID));
        for (view, recorded) in [
            (&idle_twin, &second),
            (&hidden, &first),
            (&hidden_other, &second),
        ] {
            view.update(cx, |view, _| {
                view.restore_agent_session(Some(recorded.clone()), true);
            });
        }
        start_live(&live_twin, FIRST_ID, cx);
        let workspaces = two_tab_workspace([&live_twin, &idle_twin], [&hidden, &hidden_other], cx);
        cx.update(|_, cx| {
            assert_eq!(live_twin.read(cx).agent_session(), Some(&first));
            assert!(live_twin.read(cx).conversation_is_live());
        });

        let held = cx.update(|_, cx| {
            let surface = hidden.entity_id().as_u64();
            hold_conversation(&workspaces, Some(0), surface, &hidden, None, cx)
        });
        assert!(
            held,
            "the pane never types a conversation another pane runs"
        );
        cx.update(|_, cx| {
            assert!(
                !is_waiting(Some(&first), cx),
                "a conversation already live elsewhere is not listed"
            );
            assert!(cx.global::<ForkResume>().parked.is_empty());
            let view = hidden.read(cx);
            assert!(!view.conversation_restore_pending());
            assert_eq!(view.agent_session(), None);
            assert_eq!(
                view.conversation_banner(),
                Some(&ConversationBanner::AlreadyResumed {
                    location: "pane 1 of first".to_string()
                })
            );
        });

        let held = cx.update(|_, cx| {
            let surface = hidden_other.entity_id().as_u64();
            hold_conversation(&workspaces, Some(0), surface, &hidden_other, None, cx)
        });
        assert!(held);
        cx.update(|_, cx| {
            assert!(
                is_waiting(Some(&second), cx),
                "a twin that only records the conversation does not stop the park"
            );
            assert!(hidden_other.read(cx).conversation_restore_pending());
        });
    }

    #[gpui::test]
    fn a_conversation_live_in_another_view_from_another_folder_is_never_listed(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        cx.update(|_, cx| cx.set_global(ForkResume::waiting_on(&[claude(FIRST_ID)])));
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (live_twin, shown_idle, hidden, hidden_idle) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        hidden.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        start_live_in(&live_twin, FIRST_ID, "/elsewhere", cx);
        let workspaces = two_tab_workspace([&live_twin, &shown_idle], [&hidden, &hidden_idle], cx);
        let held = cx.update(|_, cx| {
            let surface = hidden.entity_id().as_u64();
            hold_conversation(&workspaces, Some(0), surface, &hidden, None, cx)
        });
        assert!(held);
        cx.update(|_, cx| {
            assert!(!is_waiting(Some(&claude(FIRST_ID)), cx));
            assert!(cx.global::<ForkResume>().parked.is_empty());
            assert_eq!(
                hidden.read(cx).conversation_banner(),
                Some(&ConversationBanner::AlreadyResumed {
                    location: "pane 1 of first".to_string()
                })
            );
        });
    }

    #[gpui::test]
    fn a_pane_whose_own_agent_runs_live_is_never_typed_into(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (first, second) = (claude(FIRST_ID), claude(SECOND_ID));
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (shown_live, shown_idle, hidden_live, hidden_idle) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        for (view, recorded) in [(&shown_live, &first), (&hidden_live, &second)] {
            view.update(cx, |view, _| {
                view.restore_agent_session(Some(recorded.clone()), true);
            });
        }
        start_live(&shown_live, FIRST_ID, cx);
        start_live(&hidden_live, SECOND_ID, cx);
        let workspaces =
            two_tab_workspace([&shown_live, &shown_idle], [&hidden_live, &hidden_idle], cx);
        let hold = |view: &Entity<TerminalView>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let surface = view.entity_id().as_u64();
                hold_conversation(&workspaces, Some(0), surface, view, None, cx)
            })
        };
        assert!(!hold(&shown_live, cx), "no global, no change");

        let mut resume = ForkResume::load(None);
        resume.waiting = vec![first.clone(), second.clone()];
        cx.update(|_, cx| cx.set_global(resume));
        for (view, recorded) in [(&shown_live, &first), (&hidden_live, &second)] {
            assert!(
                hold(view, cx),
                "the resume of a pane whose agent runs is never written"
            );
            cx.update(|_, cx| {
                let view = view.read(cx);
                assert!(!view.conversation_restore_pending());
                assert_eq!(view.agent_session(), Some(recorded));
                assert_eq!(view.conversation_banner(), None);
                assert!(!is_waiting(Some(recorded), cx));
            });
        }
        cx.update(|_, cx| {
            let resume = cx.global::<ForkResume>();
            assert!(resume.waiting.is_empty() && resume.parked.is_empty());
        });
    }

    #[gpui::test]
    fn a_pane_whose_own_agent_is_seen_running_is_never_typed_into(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (detected, saved_tag, hidden_detected, host_seen) = (
            claude(FIRST_ID),
            claude(SECOND_ID),
            claude(THIRD_ID),
            claude(FOURTH_ID),
        );
        cx.update(|_, cx| {
            cx.set_global(ForkResume::waiting_on(&[
                detected.clone(),
                saved_tag.clone(),
                hidden_detected.clone(),
                host_seen.clone(),
            ]))
        });
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let views = [terminal(cx), terminal(cx), terminal(cx), terminal(cx)];
        let [shown_running, shown_restored, hidden_running, hidden_host] = &views;
        for (view, recorded, agent, confirmed) in [
            (
                shown_running,
                &detected,
                Some(TerminalAgent::ClaudeCode),
                true,
            ),
            (
                shown_restored,
                &saved_tag,
                Some(TerminalAgent::ClaudeCode),
                false,
            ),
            (
                hidden_running,
                &hidden_detected,
                Some(TerminalAgent::ClaudeCode),
                true,
            ),
            (hidden_host, &host_seen, None, true),
        ] {
            view.update(cx, |view, _| {
                view.restore_agent_session(Some(recorded.clone()), true);
                view.terminal.detected_agent = agent;
                view.terminal.agent_confirmed = confirmed;
            });
        }
        let workspaces = two_tab_workspace(
            [shown_running, shown_restored],
            [hidden_running, hidden_host],
            cx,
        );
        let hold = |view: &Entity<TerminalView>,
                    host: Option<TerminalAgent>,
                    cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let surface = view.entity_id().as_u64();
                hold_conversation(&workspaces, Some(0), surface, view, host, cx)
            })
        };

        for (view, recorded, host) in [
            (shown_running, &detected, None),
            (hidden_running, &hidden_detected, None),
            (hidden_host, &host_seen, Some(TerminalAgent::ClaudeCode)),
        ] {
            assert!(
                hold(view, host, cx),
                "a pane whose own agent runs is never written to"
            );
            cx.update(|_, cx| {
                let view = view.read(cx);
                assert!(!view.conversation_restore_pending());
                assert!(view.terminal.queued_raw_input_for_test().is_empty());
                assert_eq!(view.agent_session(), Some(recorded));
                assert!(
                    !is_waiting(Some(recorded), cx),
                    "its conversation leaves the list"
                );
            });
        }
        cx.update(|_, cx| assert!(cx.global::<ForkResume>().parked.is_empty()));

        assert!(
            !hold(shown_restored, None, cx),
            "an agent restored from the saved layout, which the host has not seen, does not stop the resume"
        );
        cx.update(|_, cx| {
            assert!(shown_restored.read(cx).conversation_restore_pending());
            assert!(is_waiting(Some(&saved_tag), cx));
        });
    }

    #[test]
    fn a_remembered_session_exists_only_for_claude_and_falls_back_to_idle() {
        let remembered = remembered_session(&claude(FIRST_ID), Some(Dot::Done), 7)
            .expect("a Claude conversation is remembered");
        assert_eq!(
            remembered.tool,
            crate::agent_launcher::TerminalAgent::ClaudeCode
        );
        assert_eq!(remembered.state, crate::ai_types::AgentState::Finished);
        assert_eq!(remembered.surface_id, Some(7));
        assert_eq!(remembered.fork_dot, Some(Dot::Done));
        assert!(remembered.fork_remembered);
        assert_eq!(
            remembered_session(&claude(FIRST_ID), None, 7).and_then(|session| session.fork_dot),
            Some(Dot::New),
            "a conversation with no saved dot shows Idle"
        );
        let codex = AgentSessionRef {
            runtime: "com.openai.codex".to_string(),
            id: FIRST_ID.to_string(),
            cwd: Some("/repo".to_string()),
        };
        for other in [codex, fx("/repo")] {
            assert!(remembered_session(&other, Some(Dot::Done), 7).is_none());
        }
        assert_eq!(
            fork_waiting_key(7) & FORK_WAITING_KEY_BAND,
            FORK_WAITING_KEY_BAND
        );
        assert_ne!(fork_waiting_key(7), fork_waiting_key(8));
    }

    fn empty_workspace() -> Workspace {
        Workspace::empty_with_cwd_and_id(1, "first", PathBuf::new())
    }

    #[test]
    fn a_live_session_on_the_same_surface_hides_the_remembered_one() {
        let mut workspace = empty_workspace();
        for surface in [7, 8] {
            workspace.fork_waiting.insert(
                fork_waiting_key(surface),
                remembered_session(&claude(FIRST_ID), Some(Dot::Done), surface).expect("claude"),
            );
        }
        let surfaces = |workspace: &Workspace| {
            let mut surfaces: Vec<_> = sidebar_sessions(workspace)
                .map(|session| (session.surface_id, session.fork_remembered))
                .collect();
            surfaces.sort();
            surfaces
        };
        assert_eq!(surfaces(&workspace), vec![(Some(7), true), (Some(8), true)]);
        let mut live = crate::ai_types::AgentSession::new(
            crate::agent_launcher::TerminalAgent::ClaudeCode,
            crate::ai_types::AgentState::Thinking,
        );
        live.surface_id = Some(7);
        workspace.agent_sessions.insert(1, live);
        assert_eq!(
            surfaces(&workspace),
            vec![(Some(7), false), (Some(8), true)],
            "the live session comes first and hides the remembered one of its surface"
        );
    }

    #[gpui::test]
    fn parking_puts_the_session_in_fork_waiting_never_in_agent_sessions(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let mut resume = ForkResume::load(None);
        resume.last_dots.insert(FIRST_ID.to_string(), Dot::Done);
        cx.update(|_, cx| cx.set_global(resume));
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (shown, shown_twin, hidden, hidden_twin) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        for view in [&hidden, &hidden_twin] {
            view.update(cx, |view, _| {
                view.restore_agent_session(Some(claude(FIRST_ID)), true);
            });
        }
        let mut workspaces = two_tab_workspace([&shown, &shown_twin], [&hidden, &hidden_twin], cx);
        let surface = hidden.entity_id().as_u64();
        let held =
            cx.update(|_, cx| hold_conversation(&workspaces, Some(0), surface, &hidden, None, cx));
        assert!(held);
        cx.update(|_, cx| remember_parked(&mut workspaces, surface, cx));
        let workspace = &workspaces[0];
        assert!(workspace.agent_sessions.is_empty());
        assert_eq!(workspace.fork_waiting.len(), 1);
        let remembered = workspace
            .fork_waiting
            .get(&fork_waiting_key(surface))
            .expect("the parked surface is remembered");
        assert!(remembered.fork_remembered);
        assert_eq!(remembered.fork_dot, Some(Dot::Done));
        assert_eq!(remembered.surface_id, Some(surface));
        let unparked = shown.entity_id().as_u64();
        cx.update(|_, cx| remember_parked(&mut workspaces, unparked, cx));
        assert_eq!(workspaces[0].fork_waiting.len(), 1, "only a parked surface");
    }

    fn remembered_on(workspace: &mut Workspace, surface: u64, dot: Dot) {
        workspace.fork_waiting.insert(
            fork_waiting_key(surface),
            remembered_session(&claude(FIRST_ID), Some(dot), surface).expect("claude"),
        );
    }

    #[gpui::test]
    fn a_remembered_entry_outlives_the_typed_resume_until_claude_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (shown, shown_twin, hidden, hidden_twin) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        hidden.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        let mut workspaces = two_tab_workspace([&shown, &shown_twin], [&hidden, &hidden_twin], cx);
        let surface = hidden.entity_id().as_u64();
        remembered_on(&mut workspaces[0], surface, Dot::Done);
        let recorded = HashMap::from([(surface, claude(FIRST_ID))]);
        let ended = |workspaces: &mut Vec<Workspace>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| forget_ended(workspaces, &recorded, cx))
        };

        let mut resume = ForkResume::load(None);
        resume.park(surface, claude(FIRST_ID));
        assert_eq!(resume.take_shown(|_| true), vec![surface]);
        assert!(resume.resumed(&claude(FIRST_ID)));
        assert!(ended(&mut workspaces, cx).is_empty());
        assert_eq!(sidebar_sessions(&workspaces[0]).count(), 1);

        let mut live = crate::ai_types::AgentSession::new(
            crate::agent_launcher::TerminalAgent::ClaudeCode,
            crate::ai_types::AgentState::Thinking,
        );
        live.surface_id = Some(surface);
        workspaces[0].agent_sessions.insert(1, live);
        assert!(sidebar_sessions(&workspaces[0]).all(|session| !session.fork_remembered));
        assert_eq!(ended(&mut workspaces, cx), vec![surface]);
        assert!(workspaces[0].fork_waiting.is_empty());
        assert_eq!(sidebar_sessions(&workspaces[0]).count(), 1);
    }

    #[gpui::test]
    fn an_offered_resume_ends_the_remembered_entry(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (shown, shown_twin, hidden, hidden_twin) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        hidden.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        let mut workspaces = two_tab_workspace([&shown, &shown_twin], [&hidden, &hidden_twin], cx);
        let surface = hidden.entity_id().as_u64();
        remembered_on(&mut workspaces[0], surface, Dot::Waiting);
        let recorded = HashMap::from([(surface, claude(FIRST_ID))]);
        assert!(
            cx.update(|_, cx| forget_ended(&mut workspaces, &recorded, cx))
                .is_empty()
        );

        hidden.update(cx, |view, cx| {
            view.terminal.write_to_pty(b"ls".to_vec());
            view.write_conversation_resume(cx);
            assert_eq!(
                view.conversation_banner(),
                Some(&ConversationBanner::OfferResume),
                "input typed before the resume turns it into an offer"
            );
        });
        assert_eq!(
            cx.update(|_, cx| forget_ended(&mut workspaces, &recorded, cx)),
            vec![surface],
            "an offer no longer resumes when the tab is opened"
        );
        assert!(workspaces[0].fork_waiting.is_empty());
    }

    #[gpui::test]
    fn a_remembered_entry_ends_with_its_surface_or_its_conversation(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let terminal =
            |cx: &mut VisualTestContext| cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        let (shown, shown_twin, hidden, hidden_twin) =
            (terminal(cx), terminal(cx), terminal(cx), terminal(cx));
        hidden.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(SECOND_ID)), true);
        });
        let mut workspaces = two_tab_workspace([&shown, &shown_twin], [&hidden, &hidden_twin], cx);
        let (changed, untouched) = (
            hidden.entity_id().as_u64(),
            hidden_twin.entity_id().as_u64(),
        );
        for surface in [changed, untouched, u64::MAX] {
            remembered_on(&mut workspaces[0], surface, Dot::Waiting);
        }
        let recorded = HashMap::from([
            (changed, claude(FIRST_ID)),
            (untouched, claude(FIRST_ID)),
            (u64::MAX, claude(FIRST_ID)),
        ]);
        hidden_twin.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        let mut ended = cx.update(|_, cx| forget_ended(&mut workspaces, &recorded, cx));
        ended.sort_unstable();
        let mut expected = vec![changed, u64::MAX];
        expected.sort_unstable();
        assert_eq!(ended, expected, "a changed conversation and a gone surface");
        assert!(
            workspaces[0]
                .fork_waiting
                .contains_key(&fork_waiting_key(untouched))
        );
    }
}
