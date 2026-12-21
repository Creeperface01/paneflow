use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gpui::{App, AppContext as _, Context, Entity, Global};
use paneflow_config::schema::AgentSessionRef;
use paneflow_fork::Dot;
use serde::{Deserialize, Serialize};

use crate::PaneFlowApp;
use crate::agent_launcher::TerminalAgent;
use crate::ai_types::{AgentSession, AgentState};
use crate::app::ipc_handler::find_terminal_by_surface_id;
use crate::terminal::TerminalView;
use crate::terminal::view::conversation::ConversationBanner;
use crate::workspace::Workspace;

const FORK_FILE_CAP: u64 = 1024 * 1024;
const CARRIED_CAP: usize = 1000;
const CARRIED_VERSION: u32 = 1;

pub(crate) const FORK_WAITING_KEY_BAND: u32 = 0x4000_0000;

#[derive(Default)]
pub(crate) struct WriteOrder {
    issued: AtomicU64,
    writing: Mutex<()>,
}

pub(crate) struct FileSnapshot {
    path: PathBuf,
    text: String,
    generation: u64,
    order: Arc<WriteOrder>,
}

impl FileSnapshot {
    pub(crate) fn issue(path: PathBuf, text: String, order: &Arc<WriteOrder>) -> Self {
        Self {
            path,
            text,
            generation: order.issued.fetch_add(1, Ordering::SeqCst) + 1,
            order: Arc::clone(order),
        }
    }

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

#[derive(Serialize)]
struct CarriedOut<'a> {
    version: u32,
    carried: BTreeMap<&'a str, &'static str>,
}

#[derive(Deserialize)]
struct CarriedIn {
    #[serde(default)]
    carried: BTreeMap<String, String>,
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
    carried: HashMap<String, Dot>,
    carried_path: Option<PathBuf>,
    remembered: HashMap<u64, AgentSessionRef>,
    resumed: HashMap<u64, bool>,
    kept: HashMap<u64, AgentSessionRef>,
    order: Arc<WriteOrder>,
    carried_order: Arc<WriteOrder>,
}

impl Global for ForkResume {}

impl ForkResume {
    pub(crate) fn load(home: Option<&Path>) -> Self {
        let Some(home) = home else {
            return Self::default();
        };
        let path = waiting_path_in(home);
        let carried_path = carried_path_in(home);
        Self {
            waiting: read_waiting(&path),
            last_dots: paneflow_fork::read_last_dots(&paneflow_fork::last_dots_path_in(home)),
            carried: read_carried(&carried_path),
            path: Some(path),
            carried_path: Some(carried_path),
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

    pub(crate) fn waiting_ids(&self) -> impl Iterator<Item = &str> {
        self.waiting.iter().map(|waiting| waiting.id.as_str())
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

    pub(crate) fn saved_dot(&self, id: &str) -> Option<Dot> {
        match self.last_dot(id) {
            None | Some(Dot::New) => self.carried.get(id).copied().or(self.last_dot(id)),
            saved => saved,
        }
    }

    fn carry(&mut self, id: &str, dot: Dot) -> bool {
        if self.carried.get(id) == Some(&dot) {
            return false;
        }
        self.carried.insert(id.to_string(), dot);
        while self.carried.len() > CARRIED_CAP {
            let Some(dropped) = self
                .carried
                .keys()
                .filter(|held| held.as_str() != id)
                .min()
                .cloned()
            else {
                break;
            };
            self.carried.remove(&dropped);
        }
        true
    }

    fn uncarry(&mut self, id: &str) -> bool {
        self.carried.remove(id).is_some()
    }

    pub(crate) fn retain_carried(&mut self, recorded: &[AgentSessionRef]) -> bool {
        let before = self.carried.len();
        self.carried
            .retain(|id, _| recorded.iter().any(|recorded| &recorded.id == id));
        self.carried.len() != before
    }

    fn settle(&mut self, upkeep: &Upkeep) -> bool {
        for surface in &upkeep.seen {
            self.resumed.insert(*surface, true);
        }
        for surface in &upkeep.halted {
            self.resumed.remove(surface);
            self.remembered.remove(surface);
        }
        let mut uncarried = false;
        for surface in &upkeep.ended {
            uncarried |= self.release(*surface);
        }
        uncarried
    }

    fn release(&mut self, surface: u64) -> bool {
        self.resumed.remove(&surface);
        let Some(recorded) = self.remembered.remove(&surface) else {
            return false;
        };
        let held_elsewhere = self
            .remembered
            .values()
            .any(|other| other.id == recorded.id);
        !held_elsewhere && self.uncarry(&recorded.id)
    }

    pub(crate) fn snapshot(&self) -> Option<FileSnapshot> {
        let path = self.path.clone()?;
        Some(FileSnapshot::issue(
            path,
            encode_waiting(&self.waiting),
            &self.order,
        ))
    }

    pub(crate) fn carried_snapshot(&self) -> Option<FileSnapshot> {
        let path = self.carried_path.clone()?;
        Some(FileSnapshot::issue(
            path,
            encode_carried(&self.carried),
            &self.carried_order,
        ))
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

fn resumed_outlasts(live: &AgentSession, remembered: &AgentSession, seen: bool) -> bool {
    match live.fork_dot {
        Some(Dot::New) => true,
        None => live.state != AgentState::Errored,
        dot => !seen && dot == remembered.fork_dot,
    }
}

fn standing_in<'a>(ws: &'a Workspace, live: &AgentSession) -> Option<&'a AgentSession> {
    ws.fork_waiting.values().find(|remembered| {
        remembered.fork_resumed
            && remembered.surface_id == live.surface_id
            && resumed_outlasts(live, remembered, false)
    })
}

fn shadowed_by_live(ws: &Workspace, remembered: &AgentSession) -> bool {
    ws.agent_sessions
        .values()
        .any(|live| live.surface_id == remembered.surface_id)
}

pub(crate) fn keyed_sidebar_sessions(ws: &Workspace) -> impl Iterator<Item = (u32, &AgentSession)> {
    ws.agent_sessions
        .iter()
        .map(move |(key, live)| (*key, standing_in(ws, live).unwrap_or(live)))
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
    match ws.agent_sessions.get(&key) {
        Some(live) => Some(standing_in(ws, live).unwrap_or(live)),
        None => ws
            .fork_waiting
            .get(&key)
            .filter(|remembered| !shadowed_by_live(ws, remembered)),
    }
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
        Some((recorded.clone(), resume.saved_dot(&recorded.id)))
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

fn resume_ended(banner: Option<&ConversationBanner>) -> bool {
    matches!(
        banner,
        Some(
            ConversationBanner::ResumeFailed { .. }
                | ConversationBanner::FolderMissing { .. }
                | ConversationBanner::OfferResume
        )
    )
}

pub(crate) fn mark_resumed(
    workspaces: &mut [Workspace],
    terminal: &Entity<TerminalView>,
    cx: &mut App,
) -> bool {
    let Some(resume) = cx.try_global::<ForkResume>() else {
        return false;
    };
    let surface = terminal.entity_id().as_u64();
    let view = terminal.read(cx);
    let recorded = view.agent_session().cloned();
    let kept = recorded
        .as_ref()
        .filter(|_| {
            !resume_ended(view.conversation_banner())
                && !matches!(
                    view.conversation_banner(),
                    Some(ConversationBanner::SharedFolder { .. })
                )
        })
        .and_then(|recorded| {
            let dot = resume
                .saved_dot(&recorded.id)
                .filter(|dot| *dot != Dot::New)?;
            let mut session = remembered_session(recorded, Some(dot), surface)?;
            session.fork_resumed = true;
            Some((recorded.clone(), dot, session))
        });
    let home = workspaces.iter().position(|workspace| {
        find_terminal_by_surface_id(std::slice::from_ref(workspace), surface, cx).is_some()
    });
    if let (Some((recorded, dot, session)), Some(home)) = (kept, home) {
        workspaces[home]
            .fork_waiting
            .insert(fork_waiting_key(surface), session);
        let resume = cx.global_mut::<ForkResume>();
        resume.resumed.insert(surface, false);
        let carried = resume.carry(&recorded.id, dot);
        resume.remembered.insert(surface, recorded);
        if carried {
            persist_carried(cx);
        }
        return true;
    }
    let mut changed = false;
    for workspace in workspaces.iter_mut() {
        let before = workspace.fork_waiting.len();
        workspace
            .fork_waiting
            .retain(|_, remembered| remembered.surface_id != Some(surface));
        changed |= workspace.fork_waiting.len() != before;
    }
    let resume = cx.global_mut::<ForkResume>();
    let mut uncarried = resume.release(surface);
    if let Some(recorded) = &recorded {
        uncarried |= resume.uncarry(&recorded.id);
    }
    if uncarried {
        persist_carried(cx);
    }
    changed || uncarried
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Stands,
    Seen,
    Ends,
    Halted,
}

fn remembered_standing(
    workspace: &Workspace,
    remembered: &AgentSession,
    surface: u64,
    recorded: &HashMap<u64, AgentSessionRef>,
    seen: bool,
    cx: &App,
) -> Standing {
    let lives: Vec<&AgentSession> = workspace
        .agent_sessions
        .values()
        .filter(|live| live.surface_id == Some(surface))
        .collect();
    if !lives.is_empty() && !remembered.fork_resumed {
        return Standing::Ends;
    }
    let Some(terminal) = find_terminal_by_surface_id(std::slice::from_ref(workspace), surface, cx)
    else {
        return Standing::Ends;
    };
    let view = terminal.read(cx);
    let same = recorded
        .get(&surface)
        .zip(view.agent_session())
        .is_some_and(|(remembered, now)| same_conversation(remembered, now));
    if resume_ended(view.conversation_banner()) || !same {
        return Standing::Ends;
    }
    if !remembered.fork_resumed {
        return Standing::Stands;
    }
    if lives.is_empty() {
        return if seen {
            Standing::Halted
        } else {
            Standing::Stands
        };
    }
    if !lives
        .iter()
        .all(|live| resumed_outlasts(live, remembered, seen))
    {
        return Standing::Ends;
    }
    let reset = lives.iter().any(|live| live.fork_dot == Some(Dot::New));
    if reset && !seen {
        Standing::Seen
    } else {
        Standing::Stands
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Upkeep {
    pub(crate) ended: Vec<u64>,
    pub(crate) halted: Vec<u64>,
    pub(crate) seen: Vec<u64>,
}

pub(crate) fn forget_ended(
    workspaces: &mut [Workspace],
    recorded: &HashMap<u64, AgentSessionRef>,
    resumed: &HashMap<u64, bool>,
    cx: &App,
) -> Upkeep {
    let mut upkeep = Upkeep::default();
    for workspace in workspaces {
        if workspace.fork_waiting.is_empty() {
            continue;
        }
        let standings: Vec<(u32, u64, Standing)> = workspace
            .fork_waiting
            .iter()
            .filter_map(|(key, remembered)| {
                let surface = remembered.surface_id?;
                let seen = resumed.get(&surface).copied().unwrap_or(false);
                let standing =
                    remembered_standing(workspace, remembered, surface, recorded, seen, cx);
                Some((*key, surface, standing))
            })
            .collect();
        for (key, surface, standing) in standings {
            match standing {
                Standing::Stands => {}
                Standing::Seen => upkeep.seen.push(surface),
                Standing::Ends => {
                    workspace.fork_waiting.remove(&key);
                    upkeep.ended.push(surface);
                }
                Standing::Halted => {
                    workspace.fork_waiting.remove(&key);
                    upkeep.halted.push(surface);
                }
            }
        }
    }
    upkeep
}

pub(crate) fn settle_remembered(workspaces: &mut [Workspace], cx: &mut App) -> bool {
    let Some(resume) = cx.try_global::<ForkResume>() else {
        return false;
    };
    let upkeep = forget_ended(workspaces, &resume.remembered, &resume.resumed, &*cx);
    if upkeep == Upkeep::default() {
        return false;
    }
    if cx.global_mut::<ForkResume>().settle(&upkeep) {
        persist_carried(cx);
    }
    !upkeep.ended.is_empty() || !upkeep.halted.is_empty()
}

pub(crate) fn waiting_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("waiting.json")
}

pub(crate) fn carried_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("carried.json")
}

pub(crate) fn read_fork_file(path: &Path) -> Option<String> {
    match paneflow_home::read_regular_string_capped(path, FORK_FILE_CAP) {
        Ok(text) => Some(text),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("paneflow-fork: cannot read {}: {error}", path.display());
            }
            None
        }
    }
}

pub(crate) fn read_waiting(path: &Path) -> Vec<AgentSessionRef> {
    let Some(text) = read_fork_file(path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_else(|error| {
        log::warn!("paneflow-fork: ignoring {}: {error}", path.display());
        Vec::new()
    })
}

pub(crate) fn encode_waiting(waiting: &[AgentSessionRef]) -> String {
    serde_json::to_string_pretty(waiting).unwrap_or_else(|_| "[]".to_string())
}

pub(crate) fn read_carried(path: &Path) -> HashMap<String, Dot> {
    let Some(text) = read_fork_file(path) else {
        return HashMap::new();
    };
    match serde_json::from_str::<CarriedIn>(&text) {
        Ok(file) => file
            .carried
            .into_iter()
            .filter_map(|(id, word)| Dot::parse(&word).map(|dot| (id, dot)))
            .take(CARRIED_CAP)
            .collect(),
        Err(error) => {
            log::warn!("paneflow-fork: ignoring {}: {error}", path.display());
            HashMap::new()
        }
    }
}

pub(crate) fn encode_carried(carried: &HashMap<String, Dot>) -> String {
    let file = CarriedOut {
        version: CARRIED_VERSION,
        carried: carried
            .iter()
            .map(|(id, dot)| (id.as_str(), dot.wire()))
            .collect(),
    };
    serde_json::to_string(&file).unwrap_or_default()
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
    persist_with(cx, ForkResume::snapshot);
}

fn persist_carried(cx: &mut App) {
    persist_with(cx, ForkResume::carried_snapshot);
}

fn persist_with(cx: &mut App, snapshot: impl FnOnce(&ForkResume) -> Option<FileSnapshot>) {
    let Some(snapshot) = cx.try_global::<ForkResume>().and_then(snapshot) else {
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

pub(crate) fn rearms_on_reattach(view: &TerminalView, cx: &mut Context<TerminalView>) -> bool {
    let Some(recorded) = view.agent_session().cloned() else {
        return false;
    };
    if is_waiting(Some(&recorded), cx) {
        if view.terminal.detected_agent.is_none() {
            return true;
        }
        unlist(&recorded, cx);
    }
    let surface = cx.entity_id().as_u64();
    if cx
        .try_global::<ForkResume>()
        .is_some_and(|resume| resume.carried.contains_key(&recorded.id))
    {
        cx.global_mut::<ForkResume>().kept.insert(surface, recorded);
    }
    false
}

pub(crate) fn adopt_kept(
    workspaces: &mut [Workspace],
    terminal: &Entity<TerminalView>,
    cx: &mut App,
) -> bool {
    let surface = terminal.entity_id().as_u64();
    let Some(kept) = cx
        .try_global::<ForkResume>()
        .and_then(|resume| resume.kept.get(&surface).cloned())
    else {
        return false;
    };
    let resume = cx.global_mut::<ForkResume>();
    resume.kept.remove(&surface);
    let dot = resume
        .carried
        .get(&kept.id)
        .copied()
        .filter(|dot| *dot != Dot::New);
    let same = terminal
        .read(cx)
        .agent_session()
        .is_some_and(|now| same_conversation(&kept, now));
    let Some(mut session) = dot
        .filter(|_| same)
        .and_then(|dot| remembered_session(&kept, Some(dot), surface))
    else {
        return false;
    };
    session.fork_resumed = true;
    let Some(home) = workspaces.iter_mut().find(|workspace| {
        find_terminal_by_surface_id(std::slice::from_ref(*workspace), surface, cx).is_some()
    }) else {
        return false;
    };
    home.fork_waiting.insert(fork_waiting_key(surface), session);
    let resume = cx.global_mut::<ForkResume>();
    resume.resumed.insert(surface, false);
    resume.remembered.insert(surface, kept);
    true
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
        settle_remembered(&mut self.workspaces, cx)
    }

    pub(crate) fn fork_mark_resumed(
        &mut self,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        if mark_resumed(&mut self.workspaces, terminal, cx) {
            cx.notify();
        }
    }

    pub(crate) fn fork_adopt_kept(
        &mut self,
        terminal: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        if adopt_kept(&mut self.workspaces, terminal, cx) {
            cx.notify();
        }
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
        let resume = cx.global_mut::<ForkResume>();
        let (unlisted, uncarried) = (
            resume.retain_recorded(&recorded),
            resume.retain_carried(&recorded),
        );
        if unlisted {
            persist_waiting(cx);
        }
        if uncarried {
            persist_carried(cx);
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
            cx.update(|_, cx| forget_ended(workspaces, &recorded, &HashMap::new(), cx).ended)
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
            cx.update(|_, cx| forget_ended(&mut workspaces, &recorded, &HashMap::new(), cx).ended)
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
            cx.update(|_, cx| forget_ended(&mut workspaces, &recorded, &HashMap::new(), cx).ended),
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
        let mut ended =
            cx.update(|_, cx| forget_ended(&mut workspaces, &recorded, &HashMap::new(), cx).ended);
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

    #[test]
    fn carried_statuses_round_trip_through_their_file() {
        let home = tempfile::tempdir().expect("home");
        let path = carried_path_in(home.path());
        assert_eq!(path, home.path().join("fork").join("carried.json"));
        let carried = HashMap::from([
            (FIRST_ID.to_string(), Dot::Waiting),
            (SECOND_ID.to_string(), Dot::Background),
        ]);
        let text = encode_carried(&carried);
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["version"], 1);
        assert_eq!(value["carried"].as_object().map(|held| held.len()), Some(2));
        assert_eq!(value["carried"][FIRST_ID], "waiting");
        assert_eq!(value["carried"][SECOND_ID], "background");
        paneflow_home::write_atomically(&path, text.as_bytes()).expect("carried.json");
        assert_eq!(read_carried(&path), carried);

        let mut resume = ForkResume::load(Some(home.path()));
        assert_eq!(resume.carried, carried);
        assert!(resume.uncarry(FIRST_ID));
        assert!(!resume.uncarry(FIRST_ID));
        let older = resume.carried_snapshot().expect("a home has a file");
        assert!(resume.carry(THIRD_ID, Dot::Done));
        assert!(!resume.carry(THIRD_ID, Dot::Done));
        let waiting = resume.snapshot().expect("waiting.json");
        let newer = resume.carried_snapshot().expect("a home has a file");
        assert!(newer.write().expect("newer write"));
        assert!(!older.write().expect("older write"));
        assert!(
            waiting.write().expect("waiting write"),
            "the two files keep their own order"
        );
        assert_eq!(
            read_carried(&path),
            HashMap::from([
                (SECOND_ID.to_string(), Dot::Background),
                (THIRD_ID.to_string(), Dot::Done),
            ])
        );

        let mut full = ForkResume::load(None);
        for index in 0..CARRIED_CAP {
            full.carry(&format!("a{index:04}"), Dot::Done);
        }
        assert!(full.carry("z", Dot::Waiting));
        assert_eq!(full.carried.len(), CARRIED_CAP);
        assert_eq!(full.carried.get("z"), Some(&Dot::Waiting));
        std::fs::write(&path, encode_carried(&full.carried)).expect("full file");
        assert_eq!(read_carried(&path).len(), CARRIED_CAP);
    }

    #[test]
    fn a_missing_or_corrupt_carried_file_reads_as_empty() {
        let home = tempfile::tempdir().expect("home");
        let path = carried_path_in(home.path());
        assert!(read_carried(&path).is_empty());
        std::fs::create_dir_all(path.parent().expect("fork dir")).expect("fork dir");
        for corrupt in [
            "",
            "not json",
            r#"{"version":1,"carried":["waiting"]}"#,
            r#"{"version":1,"carried":{"a":5}}"#,
            r#"{"version":1,"carried":"waiting"}"#,
        ] {
            std::fs::write(&path, corrupt).expect("corrupt file");
            assert!(read_carried(&path).is_empty(), "{corrupt:?}");
        }
        std::fs::write(&path, r#"{"version":1,"carried":{"a":"busy","b":"done"}}"#)
            .expect("unknown word");
        assert_eq!(
            read_carried(&path),
            HashMap::from([("b".to_string(), Dot::Done)]),
            "an unknown word is skipped"
        );
        assert!(
            ForkResume::load(None).carried_snapshot().is_none(),
            "no home, no file"
        );
    }

    #[test]
    fn a_carried_status_stands_in_for_a_saved_idle() {
        let mut resume = ForkResume::load(None);
        for (last, carried, saved) in [
            (Some(Dot::New), Some(Dot::Waiting), Some(Dot::Waiting)),
            (None, Some(Dot::Error), Some(Dot::Error)),
            (Some(Dot::Done), Some(Dot::Waiting), Some(Dot::Done)),
            (Some(Dot::New), None, Some(Dot::New)),
            (None, None, None),
        ] {
            resume.last_dots.clear();
            resume.carried.clear();
            if let Some(dot) = last {
                resume.last_dots.insert(FIRST_ID.to_string(), dot);
            }
            if let Some(dot) = carried {
                resume.carried.insert(FIRST_ID.to_string(), dot);
            }
            assert_eq!(
                resume.saved_dot(FIRST_ID),
                saved,
                "last {last:?}, carried {carried:?}"
            );
        }
    }

    #[test]
    fn startup_keeps_only_the_carried_statuses_a_restored_pane_can_use() {
        let mut resume = ForkResume::load(None);
        resume.carry(FIRST_ID, Dot::Waiting);
        resume.carry(SECOND_ID, Dot::Done);
        assert!(resume.retain_carried(&[claude_in(FIRST_ID, "/elsewhere"), fx("/repo")]));
        assert_eq!(
            resume.carried,
            HashMap::from([(FIRST_ID.to_string(), Dot::Waiting)])
        );
        assert!(!resume.retain_carried(&[claude(FIRST_ID)]));
    }

    fn saved(last: Option<Dot>, carried: Option<Dot>) -> ForkResume {
        let mut resume = ForkResume::load(None);
        if let Some(dot) = last {
            resume.last_dots.insert(FIRST_ID.to_string(), dot);
        }
        if let Some(dot) = carried {
            resume.carried.insert(FIRST_ID.to_string(), dot);
        }
        resume
    }

    type Terminals = [Entity<TerminalView>; 4];

    fn startup(
        resume: ForkResume,
        restored: usize,
        cx: &mut VisualTestContext,
    ) -> (Terminals, Vec<Workspace>, u64) {
        cx.executor().allow_parking();
        cx.update(|_, cx| cx.set_global(resume));
        let terminals: Terminals =
            std::array::from_fn(|_| cx.new(|cx| TerminalView::display_only_for_test(1, cx)));
        terminals[restored].update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        let [shown, shown_twin, hidden, hidden_twin] = &terminals;
        let workspaces = two_tab_workspace([shown, shown_twin], [hidden, hidden_twin], cx);
        let surface = terminals[restored].entity_id().as_u64();
        (terminals, workspaces, surface)
    }

    fn park_and_remember(
        workspaces: &mut [Workspace],
        terminal: &Entity<TerminalView>,
        cx: &mut VisualTestContext,
    ) {
        let surface = terminal.entity_id().as_u64();
        assert!(cx.update(|_, cx| hold_conversation(
            workspaces,
            Some(0),
            surface,
            terminal,
            None,
            cx
        )));
        assert!(cx.update(|_, cx| remember_parked(workspaces, surface, cx)));
    }

    fn show_held_tab(workspaces: &mut [Workspace], surface: u64, cx: &mut VisualTestContext) {
        workspaces[0].set_active_tab(1);
        assert!(cx.update(|_, cx| tab_is_shown(workspaces, Some(0), surface, cx)));
        let released = cx.update(|_, cx| {
            cx.global_mut::<ForkResume>()
                .take_shown(|parked| parked == surface)
        });
        assert_eq!(released, vec![surface]);
    }

    fn drain_writes(
        workspaces: &mut [Workspace],
        terminal: &Entity<TerminalView>,
        cx: &mut VisualTestContext,
    ) {
        let surface = terminal.entity_id().as_u64();
        cx.update(|_, cx| {
            assert!(!hold_conversation(
                workspaces,
                Some(0),
                surface,
                terminal,
                None,
                cx
            ));
            take_off_the_list(terminal, cx);
            terminal.update(cx, |view, cx| view.write_conversation_resume(cx));
            mark_resumed(workspaces, terminal, cx);
        });
    }

    fn entry_of(workspaces: &[Workspace], surface: u64) -> Option<&AgentSession> {
        workspaces[0].fork_waiting.get(&fork_waiting_key(surface))
    }

    fn carried_now(cx: &mut VisualTestContext) -> HashMap<String, Dot> {
        cx.update(|_, cx| cx.global::<ForkResume>().carried.clone())
    }

    fn claude_row(
        state: &str,
        foreground: bool,
        dot: Option<Dot>,
    ) -> crate::app::host_agents::HostAgentRow {
        crate::app::host_agents::row_from_snapshot(&serde_json::json!({
            "session": paneflow_config::schema::SessionId::new().to_string(),
            "live": true,
            "activity": {"tool": "claude", "state": state, "source": "hook", "updated_at_ms": 1},
            "foreground_runtime_id": foreground.then_some("com.anthropic.claude-code"),
            "fork_dot": dot.map(Dot::wire),
        }))
        .expect("row")
    }

    fn worker_reports(
        workspaces: &mut [Workspace],
        surface: u64,
        row: &crate::app::host_agents::HostAgentRow,
    ) {
        crate::app::host_agents::seed_projected_session(
            &mut workspaces[0].agent_sessions,
            row,
            surface,
            |_| None,
        );
    }

    fn settle(workspaces: &mut [Workspace], cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| settle_remembered(workspaces, cx))
    }

    fn on_surface(workspace: &Workspace, surface: u64) -> Vec<(Option<Dot>, bool)> {
        sidebar_sessions(workspace)
            .filter(|session| session.surface_id == Some(surface))
            .map(|session| (session.fork_dot, session.fork_remembered))
            .collect()
    }

    fn resumed_and_seen(surface: u64, cx: &mut VisualTestContext) -> Option<bool> {
        cx.update(|_, cx| cx.global::<ForkResume>().resumed.get(&surface).copied())
    }

    #[gpui::test]
    fn the_tab_shown_at_startup_keeps_its_saved_status_after_its_resume(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Waiting), None), 0, cx);
        assert!(entry_of(&workspaces, surface).is_none(), "never held");

        drain_writes(&mut workspaces, &terminals[0], cx);
        let entry = entry_of(&workspaces, surface).expect("the resumed tab keeps its status");
        assert_eq!(entry.fork_dot, Some(Dot::Waiting));
        assert!(entry.fork_remembered);
        assert!(entry.fork_resumed);
        assert!(workspaces[0].agent_sessions.is_empty());
        assert_eq!(carried_now(cx).get(FIRST_ID), Some(&Dot::Waiting));
        assert_eq!(resumed_and_seen(surface, cx), Some(false));

        assert!(!settle(&mut workspaces, cx), "it stands until Claude acts");
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::Waiting), true)]
        );
    }

    #[gpui::test]
    fn a_held_tab_keeps_its_badge_after_its_resume(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Done), None), 2, cx);
        park_and_remember(&mut workspaces, &terminals[2], cx);
        let held = entry_of(&workspaces, surface).expect("held");
        assert_eq!(held.fork_dot, Some(Dot::Done));
        assert!(held.fork_remembered && !held.fork_resumed);
        assert!(carried_now(cx).is_empty(), "holding carries nothing");

        show_held_tab(&mut workspaces, surface, cx);
        drain_writes(&mut workspaces, &terminals[2], cx);
        let entry = entry_of(&workspaces, surface).expect("the entry stays");
        assert_eq!(entry.fork_dot, Some(Dot::Done));
        assert!(entry.fork_remembered && entry.fork_resumed);
        assert_eq!(workspaces[0].fork_waiting.len(), 1);
        assert_eq!(carried_now(cx).get(FIRST_ID), Some(&Dot::Done));
        assert!(!settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_some());
    }

    #[gpui::test]
    fn a_resumed_badge_stays_while_the_live_session_is_idle(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Waiting), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);

        for (dot, seen) in [(None, false), (Some(Dot::New), true)] {
            worker_reports(&mut workspaces, surface, &claude_row("finished", true, dot));
            assert_eq!(workspaces[0].agent_sessions.len(), 1, "{dot:?}");
            assert!(!settle(&mut workspaces, cx), "{dot:?}");
            assert!(entry_of(&workspaces, surface).is_some(), "{dot:?}");
            assert_eq!(
                on_surface(&workspaces[0], surface),
                vec![(Some(Dot::Waiting), true)],
                "{dot:?}: the remembered Waiting stands in for the idle live session"
            );
            assert_eq!(
                resumed_and_seen(surface, cx),
                Some(seen),
                "{dot:?}: only an idle dot counts as seen"
            );
        }
        cx.update(|_, cx| {
            let candidates = crate::app::sidebar::agents::agent_candidates(&workspaces, None, cx);
            assert_eq!(candidates.len(), 1, "one row for the surface");
            assert!(is_remembered_candidate(&workspaces, &candidates[0]));
            assert!(
                crate::app::sidebar::agents::awaiting_agent_surfaces(&workspaces, None, cx)
                    .is_empty(),
                "a remembered Needs you never raises attention"
            );
            let targets = crate::app::agent_send::workspace_agent_targets(&workspaces, 0, cx);
            assert_eq!(
                targets
                    .iter()
                    .map(|target| target.surface_id)
                    .collect::<Vec<_>>(),
                vec![surface],
                "the resumed Claude still takes a message"
            );
        });
    }

    #[gpui::test]
    fn a_resumed_badge_ends_when_claude_acts(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Waiting), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("thinking", true, Some(Dot::Working)),
        );
        assert!(settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(!carried_now(cx).contains_key(FIRST_ID));
        assert_eq!(resumed_and_seen(surface, cx), None);
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::Working), false)]
        );
    }

    #[gpui::test]
    fn a_resumed_badge_ends_when_claude_exits_without_acting(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Error), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));
        assert_eq!(resumed_and_seen(surface, cx), Some(true));

        terminals[0].update(cx, |view, cx| {
            view.apply_agent_session_signal(
                AgentSessionSignal::Ended {
                    reason: Some("prompt_input_exit"),
                },
                cx,
            );
        });
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", false, None),
        );
        assert!(
            workspaces[0].agent_sessions.is_empty(),
            "upstream drops a finished session once Claude leaves the foreground"
        );
        assert!(settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(carried_now(cx).is_empty());
        assert!(on_surface(&workspaces[0], surface).is_empty());
    }

    #[gpui::test]
    fn a_resumed_badge_ends_when_claude_crashes(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Done), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("errored", false, None),
        );
        assert_eq!(
            workspaces[0].agent_sessions.len(),
            1,
            "upstream keeps a crashed agent's error"
        );
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(None, false)],
            "the crash shows at once"
        );
        assert!(settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(carried_now(cx).is_empty());
    }

    #[gpui::test]
    fn stopping_claude_with_paneflow_keeps_its_carried_status(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Waiting), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));

        terminals[0].update(cx, |view, cx| {
            view.apply_agent_session_signal(
                AgentSessionSignal::Ended {
                    reason: Some("other"),
                },
                cx,
            );
        });
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", false, None),
        );
        assert!(settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_none());
        assert_eq!(resumed_and_seen(surface, cx), None);
        cx.update(|_, cx| {
            assert_eq!(
                terminals[0].read(cx).agent_session(),
                Some(&claude(FIRST_ID)),
                "a stopped session keeps its conversation for the next start"
            );
        });
        assert_eq!(
            carried_now(cx).get(FIRST_ID),
            Some(&Dot::Waiting),
            "the next start shows it again"
        );
    }

    #[gpui::test]
    fn a_resumed_badge_outlasts_the_status_left_from_before_the_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Waiting), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("waiting_for_input", true, Some(Dot::Waiting)),
        );
        assert!(
            !settle(&mut workspaces, cx),
            "the state file still says waiting"
        );
        assert_eq!(resumed_and_seen(surface, cx), Some(false));
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::Waiting), true)]
        );

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));
        assert_eq!(resumed_and_seen(surface, cx), Some(true));

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("waiting_for_input", true, Some(Dot::Waiting)),
        );
        assert!(
            settle(&mut workspaces, cx),
            "a question asked after the resume is live"
        );
        assert!(entry_of(&workspaces, surface).is_none());
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::Waiting), false)]
        );
    }

    #[gpui::test]
    fn a_resumed_badge_outlasts_a_dotless_session_then_the_stale_status(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Waiting), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);

        for (state, dot, seen) in [
            ("finished", None, false),
            ("waiting_for_input", Some(Dot::Waiting), false),
            ("finished", Some(Dot::New), true),
        ] {
            worker_reports(&mut workspaces, surface, &claude_row(state, true, dot));
            assert!(!settle(&mut workspaces, cx), "{dot:?}");
            assert!(entry_of(&workspaces, surface).is_some(), "{dot:?}");
            assert_eq!(
                carried_now(cx).get(FIRST_ID),
                Some(&Dot::Waiting),
                "{dot:?}"
            );
            assert_eq!(
                on_surface(&workspaces[0], surface),
                vec![(Some(Dot::Waiting), true)],
                "{dot:?}: only the remembered Waiting shows"
            );
            assert_eq!(resumed_and_seen(surface, cx), Some(seen), "{dot:?}");
        }
    }

    #[gpui::test]
    fn a_resumed_error_outlasts_the_stale_error_left_from_before_the_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Error), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("errored", true, Some(Dot::Error)),
        );
        assert!(
            !settle(&mut workspaces, cx),
            "a stale error dot declares the errored state, which is no crash"
        );
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::Error), true)]
        );
        assert_eq!(carried_now(cx).get(FIRST_ID), Some(&Dot::Error));

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));
        assert_eq!(resumed_and_seen(surface, cx), Some(true));

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("errored", true, Some(Dot::Error)),
        );
        assert!(
            settle(&mut workspaces, cx),
            "an error after the resume is live"
        );
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(carried_now(cx).is_empty());
    }

    #[gpui::test]
    fn a_saved_idle_shows_the_live_badge_after_the_resume(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::New), None), 2, cx);
        park_and_remember(&mut workspaces, &terminals[2], cx);
        assert_eq!(
            entry_of(&workspaces, surface).and_then(|held| held.fork_dot),
            Some(Dot::New)
        );
        show_held_tab(&mut workspaces, surface, cx);
        drain_writes(&mut workspaces, &terminals[2], cx);
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(carried_now(cx).is_empty());
        assert_eq!(resumed_and_seen(surface, cx), None);

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::New), false)]
        );
    }

    #[gpui::test]
    fn a_resumed_badge_survives_another_cwd(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) = startup(saved(Some(Dot::Done), None), 0, cx);
        drain_writes(&mut workspaces, &terminals[0], cx);
        start_live_in(&terminals[0], FIRST_ID, "/elsewhere", cx);
        cx.update(|_, cx| {
            assert_eq!(
                terminals[0].read(cx).agent_session(),
                Some(&claude_in(FIRST_ID, "/elsewhere"))
            );
        });
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_some());
        assert_eq!(carried_now(cx).get(FIRST_ID), Some(&Dot::Done));
    }

    #[gpui::test]
    fn an_offered_resume_carries_nothing(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) =
            startup(saved(Some(Dot::New), Some(Dot::Waiting)), 0, cx);
        terminals[0].update(cx, |view, _| view.terminal.write_to_pty(b"ls".to_vec()));
        drain_writes(&mut workspaces, &terminals[0], cx);
        cx.update(|_, cx| {
            assert_eq!(
                terminals[0].read(cx).conversation_banner(),
                Some(&ConversationBanner::OfferResume)
            );
        });
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(
            carried_now(cx).is_empty(),
            "an offer drops the status it carried"
        );
        assert_eq!(resumed_and_seen(surface, cx), None);
    }

    #[gpui::test]
    fn a_live_owner_elsewhere_carries_nothing(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (terminals, mut workspaces, surface) =
            startup(saved(Some(Dot::New), Some(Dot::Waiting)), 2, cx);
        park_and_remember(&mut workspaces, &terminals[2], cx);
        assert_eq!(
            entry_of(&workspaces, surface).and_then(|held| held.fork_dot),
            Some(Dot::Waiting),
            "a held tab shows the status it carried"
        );
        show_held_tab(&mut workspaces, surface, cx);
        cx.update(|_, cx| {
            take_off_the_list(&terminals[2], cx);
            terminals[2].update(cx, |view, cx| {
                view.mark_conversation_live_owner("pane 1 of other".to_string(), cx);
            });
        });
        assert!(settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_none());
        assert!(carried_now(cx).is_empty());
        assert_eq!(resumed_and_seen(surface, cx), None);
    }

    fn kept_restart(
        resume: ForkResume,
        cx: &mut VisualTestContext,
    ) -> (Entity<TerminalView>, Entity<TerminalView>, Vec<Workspace>) {
        cx.update(|_, cx| cx.set_global(resume));
        let terminals: Terminals =
            std::array::from_fn(|_| cx.new(|cx| TerminalView::display_only_for_test(1, cx)));
        let [shown, shown_twin, kept, other] = &terminals;
        kept.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(FIRST_ID)), true);
        });
        other.update(cx, |view, _| {
            view.restore_agent_session(Some(claude(SECOND_ID)), true);
        });
        let workspaces = two_tab_workspace([shown, shown_twin], [kept, other], cx);
        (kept.clone(), other.clone(), workspaces)
    }

    fn adopt(
        workspaces: &mut [Workspace],
        terminal: &Entity<TerminalView>,
        cx: &mut VisualTestContext,
    ) -> bool {
        cx.update(|_, cx| adopt_kept(workspaces, terminal, cx))
    }

    #[gpui::test]
    fn a_kept_session_without_a_carry_carries_nothing(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let mut resume = ForkResume::waiting_on(&[claude(SECOND_ID)]);
        resume.carry(SECOND_ID, Dot::Done);
        let (kept, waiting, mut workspaces) = kept_restart(resume, cx);

        assert!(!kept.update(cx, |view, cx| rearms_on_reattach(view, cx)));
        assert!(waiting.update(cx, |view, cx| rearms_on_reattach(view, cx)));
        assert!(!adopt(&mut workspaces, &kept, cx));
        assert!(!adopt(&mut workspaces, &waiting, cx));
        assert!(workspaces[0].fork_waiting.is_empty());
        assert_eq!(
            carried_now(cx),
            HashMap::from([(SECOND_ID.to_string(), Dot::Done)]),
            "a kept session with nothing carried carries nothing, and a re-armed one keeps its carry for its typed resume"
        );
    }

    #[gpui::test]
    fn a_kept_session_keeps_its_carried_status_across_a_keep_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        let mut resume = ForkResume::waiting_on(&[claude(SECOND_ID)]);
        resume.carry(FIRST_ID, Dot::Waiting);
        resume.carry(SECOND_ID, Dot::Done);
        let (kept, running, mut workspaces) = kept_restart(resume, cx);
        running.update(cx, |view, _| {
            view.terminal.detected_agent = Some(TerminalAgent::ClaudeCode);
        });

        assert!(!kept.update(cx, |view, cx| rearms_on_reattach(view, cx)));
        assert!(
            !running.update(cx, |view, cx| rearms_on_reattach(view, cx)),
            "a pane whose agent runs is never re-armed"
        );
        assert!(cx.update(|_, cx| !cx.global::<ForkResume>().is_waiting(&claude(SECOND_ID))));
        assert!(adopt(&mut workspaces, &kept, cx));
        assert!(adopt(&mut workspaces, &running, cx));
        assert!(!adopt(&mut workspaces, &kept, cx), "adopted once");
        for (terminal, dot) in [(&kept, Dot::Waiting), (&running, Dot::Done)] {
            let surface = terminal.entity_id().as_u64();
            let entry = entry_of(&workspaces, surface).expect("the kept tab keeps its status");
            assert_eq!(entry.fork_dot, Some(dot));
            assert!(entry.fork_remembered && entry.fork_resumed);
            assert_eq!(resumed_and_seen(surface, cx), Some(false));
            assert!(
                terminal.read_with(cx, |view, _| view
                    .terminal
                    .queued_raw_input_for_test()
                    .is_empty()),
                "nothing is typed"
            );
        }
        assert_eq!(
            carried_now(cx),
            HashMap::from([
                (FIRST_ID.to_string(), Dot::Waiting),
                (SECOND_ID.to_string(), Dot::Done),
            ])
        );

        let surface = kept.entity_id().as_u64();
        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("finished", true, Some(Dot::New)),
        );
        assert!(!settle(&mut workspaces, cx));
        assert_eq!(resumed_and_seen(surface, cx), Some(true));
        assert_eq!(
            on_surface(&workspaces[0], surface),
            vec![(Some(Dot::Waiting), true)]
        );

        worker_reports(
            &mut workspaces,
            surface,
            &claude_row("thinking", true, Some(Dot::Working)),
        );
        assert!(settle(&mut workspaces, cx));
        assert!(entry_of(&workspaces, surface).is_none());
        assert_eq!(
            carried_now(cx),
            HashMap::from([(SECOND_ID.to_string(), Dot::Done)])
        );
    }
}
