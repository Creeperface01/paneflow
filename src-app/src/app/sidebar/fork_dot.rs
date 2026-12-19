use std::cmp::Reverse;

use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb,
};
use paneflow_fork::Dot;

use super::agents::AgentRank;
use super::agents_section::AgentGroupStatus;
use super::lane::Lane;
use super::lane::{
    STATUS_BADGE_HEIGHT, STATUS_BADGE_PADDING_X, STATUS_BADGE_RADIUS, STATUS_BADGE_TINT_DARK,
    STATUS_BADGE_TINT_LIGHT,
};
use super::{SidebarAgentState, SidebarAgentSummary, lane_state};
use crate::agent_launcher::TerminalAgent;
use crate::ai_types::AgentSession;
use crate::app::pull_request::PullRequest;
use crate::ui_primitives::TooltipDelayExt;

const BADGE_GLYPH_SIZE: f32 = 6.;
const BADGE_GLYPH_GAP: f32 = 4.;
const BADGE_RING_STROKE: f32 = 1.5;
const BADGE_OUTLINE_STROKE: f32 = 1.;

const NEW_DARK: u32 = 0xf5f5f5;
const NEW_LIGHT: u32 = 0xffffff;
const DONE_DARK: u32 = 0x4ade80;
const DONE_LIGHT: u32 = 0x15803d;
const BACKGROUND_DARK: u32 = 0xc084fc;
const BACKGROUND_LIGHT: u32 = 0x9333ea;
const WORKING_DARK: u32 = 0x3b82f6;
const WORKING_LIGHT: u32 = 0x2563eb;
const WAITING: u32 = 0xfacc15;
const WAITING_OUTLINE_LIGHT: u32 = 0xa16207;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Badge {
    pub dot: Dot,
    pub remembered: bool,
    pub resumed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BadgeGlyph {
    Dot,
    Ring,
    Warning,
}

impl Badge {
    pub(super) fn live(dot: Dot) -> Self {
        Self {
            dot,
            remembered: false,
            resumed: false,
        }
    }

    pub(super) fn remembered(dot: Dot) -> Self {
        Self {
            dot,
            remembered: true,
            resumed: false,
        }
    }

    pub(super) fn of_session(session: &AgentSession) -> Option<Self> {
        session.fork_dot.map(|dot| {
            let badge = if session.fork_remembered {
                Self::remembered(dot)
            } else {
                Self::live(dot)
            };
            Self {
                resumed: session.fork_resumed,
                ..badge
            }
        })
    }

    pub(super) fn stopped(self) -> bool {
        self.remembered && matches!(self.dot, Dot::Working | Dot::Background)
    }

    pub(super) fn word(self) -> &'static str {
        if self.stopped() {
            return "Stopped";
        }
        match self.dot {
            Dot::Waiting => "Needs you",
            Dot::Error => "Error",
            Dot::Working => "Working",
            Dot::Background => "Background",
            Dot::Done => "Done",
            Dot::New => "Idle",
        }
    }

    pub(super) fn tooltip(self) -> &'static str {
        if !self.remembered {
            return self.dot.tooltip();
        }
        if self.resumed {
            return match self.dot {
                Dot::Waiting => {
                    "Needed you before the restart; the question was lost, so ask again"
                }
                Dot::Error => "Error before the restart; resumed and waiting for your next message",
                Dot::Done => "Done before the restart; resumed and waiting for your next message",
                Dot::Working => {
                    "Was working when PaneFlow stopped; resumed, tell Claude to continue"
                }
                Dot::Background => {
                    "Was running a background task when PaneFlow stopped; resumed, tell Claude to continue"
                }
                Dot::New => Dot::New.tooltip(),
            };
        }
        match self.dot {
            Dot::Waiting => "Needed you before the restart; resumes when you open this tab",
            Dot::Error => "Error before the restart; resumes when you open this tab",
            Dot::Done => "Done before the restart; resumes when you open this tab",
            Dot::New => "Idle before the restart; resumes when you open this tab",
            Dot::Working => "Was working when PaneFlow stopped; resumes when you open this tab",
            Dot::Background => {
                "Was running a background task when PaneFlow stopped; resumes when you open this tab"
            }
        }
    }

    pub(super) fn glyph(self) -> BadgeGlyph {
        if self.stopped() {
            BadgeGlyph::Warning
        } else if self.remembered {
            BadgeGlyph::Ring
        } else {
            BadgeGlyph::Dot
        }
    }

    pub(super) fn selector(self) -> String {
        let wire = self.dot.wire();
        if self.stopped() {
            format!("fork-dot-{wire}-stopped")
        } else if self.remembered {
            format!("fork-dot-{wire}-remembered")
        } else {
            format!("fork-dot-{wire}")
        }
    }
}

pub(super) fn badge_label(badge: Badge, count: usize) -> String {
    if count > 1 {
        format!("{} \u{b7} {count}", badge.word())
    } else {
        badge.word().to_string()
    }
}

pub(super) fn remembered_rank(dot: Option<Dot>) -> AgentRank {
    match dot {
        Some(Dot::Waiting) => AgentRank::Blocked,
        Some(Dot::Error) => AgentRank::Errored,
        Some(Dot::Done) => AgentRank::Done,
        Some(Dot::Working | Dot::Background) => AgentRank::Working,
        Some(Dot::New) => AgentRank::Idle,
        None => AgentRank::NoStatus,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ranked {
    pub dot: Option<Dot>,
    pub rank: AgentRank,
    pub tool: TerminalAgent,
    pub remembered: bool,
    pub resumed: bool,
}

impl Ranked {
    pub(super) fn of(session: &AgentSession, rank: AgentRank) -> Self {
        Self {
            dot: session.fork_dot,
            rank,
            tool: session.tool,
            remembered: session.fork_remembered,
            resumed: session.fork_resumed,
        }
    }

    fn badge(self) -> Option<Badge> {
        self.dot.map(|dot| Badge {
            dot,
            remembered: self.remembered,
            resumed: self.resumed,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pick {
    Dot { badge: Badge, rank: AgentRank },
    Other(AgentRank),
}

impl Pick {
    fn of((badge, rank): (Option<Badge>, AgentRank)) -> Self {
        match badge {
            Some(badge) => Self::Dot { badge, rank },
            None => Self::Other(rank),
        }
    }

    fn urgency(self) -> (Option<Dot>, Reverse<AgentRank>, bool, bool) {
        match self {
            Self::Dot { badge, rank } => (Some(badge.dot), Reverse(rank), true, !badge.remembered),
            Self::Other(rank) => (other_agent_level(rank), Reverse(rank), false, true),
        }
    }
}

fn other_agent_level(rank: AgentRank) -> Option<Dot> {
    match rank {
        AgentRank::Blocked => Some(Dot::Waiting),
        AgentRank::Errored => Some(Dot::Error),
        AgentRank::Working => Some(Dot::Working),
        AgentRank::Done => Some(Dot::Done),
        AgentRank::Idle => Some(Dot::New),
        AgentRank::NoStatus => None,
    }
}

pub(super) fn pick(sessions: &[(Option<Badge>, AgentRank)]) -> Option<Pick> {
    sessions
        .iter()
        .copied()
        .map(Pick::of)
        .max_by_key(|pick| pick.urgency())
        .filter(|winner| !matches!(winner, Pick::Other(AgentRank::Idle | AgentRank::NoStatus)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ForkMark {
    pub badge: Badge,
    pub idle: bool,
}

pub(super) fn summary(
    sessions: &[Ranked],
    unclaimed_results: usize,
) -> Option<Option<SidebarAgentSummary>> {
    if sessions.iter().all(|ranked| ranked.dot.is_none()) {
        return None;
    }
    let unclaimed = std::iter::repeat_n((None, AgentRank::Done), unclaimed_results);
    let ranked: Vec<_> = sessions
        .iter()
        .map(|&session| (session.badge(), session.rank))
        .chain(unclaimed)
        .collect();
    Some(match pick(&ranked) {
        Some(Pick::Dot { badge, rank }) => Some(dot_summary(&ranked, badge, rank)),
        Some(Pick::Other(rank)) => other_agent_summary(&ranked, sessions, rank),
        None => None,
    })
}

fn dot_summary(
    ranked: &[(Option<Badge>, AgentRank)],
    badge: Badge,
    rank: AgentRank,
) -> SidebarAgentSummary {
    let shown = lane_state(rank);
    let live_cue =
        shown.filter(|state| !(badge.remembered && *state == SidebarAgentState::Thinking));
    SidebarAgentSummary {
        state: live_cue.unwrap_or(SidebarAgentState::Finished),
        count: ranked
            .iter()
            .filter(|(held, _)| {
                held.is_some_and(|held| held.dot == badge.dot && held.word() == badge.word())
            })
            .count(),
        tint: None,
        fork: Some(ForkMark {
            badge,
            idle: shown.is_none(),
        }),
    }
}

fn other_agent_summary(
    ranked: &[(Option<Badge>, AgentRank)],
    sessions: &[Ranked],
    rank: AgentRank,
) -> Option<SidebarAgentSummary> {
    Some(SidebarAgentSummary {
        state: lane_state(rank)?,
        count: ranked
            .iter()
            .filter(|&&(badge, held)| badge.is_none() && held == rank)
            .count(),
        tint: (rank == AgentRank::Working)
            .then(|| working_tint(sessions))
            .flatten(),
        fork: None,
    })
}

fn working_tint(sessions: &[Ranked]) -> Option<u32> {
    let mut tools = sessions
        .iter()
        .filter(|session| session.rank == AgentRank::Working)
        .map(|session| session.tool);
    let first = tools.next()?;
    tools
        .all(|tool| tool == first)
        .then_some(first)
        .and_then(TerminalAgent::accent)
}

pub(super) fn is_idle_mark(summary: Option<SidebarAgentSummary>) -> bool {
    summary
        .and_then(|summary| summary.fork)
        .is_some_and(|mark| mark.idle)
}

pub(super) fn mark_group(summary: Option<SidebarAgentSummary>) -> Option<AgentGroupStatus> {
    let mark = summary?.fork?;
    if mark.idle {
        Some(AgentGroupStatus::Idle)
    } else if mark.badge.stopped() {
        Some(AgentGroupStatus::Working)
    } else {
        None
    }
}

pub(super) fn is_remembered(badge: Option<Badge>) -> bool {
    badge.is_some_and(|badge| badge.remembered)
}

pub(super) fn spoken_state(badge: Option<Badge>) -> Option<&'static str> {
    badge.filter(|badge| badge.remembered).map(Badge::tooltip)
}

pub(super) fn yields_to_pull_request(
    summary: SidebarAgentSummary,
    pull_request: Option<PullRequest>,
) -> bool {
    is_idle_mark(Some(summary)) && super::lane::infer_lane(None, pull_request).is_some()
}

pub(super) fn lane_dot(lane: Lane) -> Option<(Badge, usize)> {
    match lane {
        Lane::Agent(SidebarAgentSummary {
            fork: Some(mark),
            count,
            ..
        }) => Some((mark.badge, count)),
        Lane::Agent(_) | Lane::PullRequest(_) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DotInk {
    fill: gpui::Hsla,
    outline: Option<gpui::Hsla>,
}

impl DotInk {
    fn text(self) -> gpui::Hsla {
        self.outline.unwrap_or(self.fill)
    }
}

fn dot_ink(dot: Dot, ui: crate::theme::UiColors) -> DotInk {
    let hex = |value: u32| gpui::Hsla::from(rgb(value));
    let light = ui.base.l > 0.5;
    let (fill, outline) = match (dot, light) {
        (Dot::New, false) => (hex(NEW_DARK), None),
        (Dot::New, true) => (hex(NEW_LIGHT), Some(ui.muted)),
        (Dot::Done, false) => (hex(DONE_DARK), None),
        (Dot::Done, true) => (hex(DONE_LIGHT), None),
        (Dot::Background, false) => (hex(BACKGROUND_DARK), None),
        (Dot::Background, true) => (hex(BACKGROUND_LIGHT), None),
        (Dot::Working, false) => (hex(WORKING_DARK), None),
        (Dot::Working, true) => (hex(WORKING_LIGHT), None),
        (Dot::Error, _) => (ui.agent_error, None),
        (Dot::Waiting, false) => (hex(WAITING), None),
        (Dot::Waiting, true) => (hex(WAITING), Some(hex(WAITING_OUTLINE_LIGHT))),
    };
    DotInk { fill, outline }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BadgeInk {
    pub text: gpui::Hsla,
    pub fill: Option<gpui::Hsla>,
    pub outline: Option<gpui::Hsla>,
}

pub(super) fn badge_ink(badge: Badge, ui: crate::theme::UiColors) -> BadgeInk {
    let text = dot_ink(badge.dot, ui).text();
    if badge.remembered {
        return BadgeInk {
            text,
            fill: None,
            outline: Some(text),
        };
    }
    let tint = if ui.base.l > 0.5 {
        STATUS_BADGE_TINT_LIGHT
    } else {
        STATUS_BADGE_TINT_DARK
    };
    BadgeInk {
        text,
        fill: Some(text.opacity(tint)),
        outline: None,
    }
}

fn render_badge_glyph(glyph: BadgeGlyph, color: gpui::Hsla) -> AnyElement {
    match glyph {
        BadgeGlyph::Dot => div()
            .flex_none()
            .size(px(BADGE_GLYPH_SIZE))
            .rounded_full()
            .bg(color)
            .into_any_element(),
        BadgeGlyph::Ring => div()
            .flex_none()
            .size(px(BADGE_GLYPH_SIZE))
            .rounded_full()
            .border(px(BADGE_RING_STROKE))
            .border_color(color)
            .into_any_element(),
        BadgeGlyph::Warning => div().flex_none().child("\u{26a0}").into_any_element(),
    }
}

pub(super) fn render_badge(
    badge: Badge,
    count: usize,
    row_key: &str,
    ui: crate::theme::UiColors,
) -> AnyElement {
    let ink = badge_ink(badge, ui);
    let tooltip = SharedString::from(badge.tooltip());
    let pill = crate::ui_primitives::squircle_skin(
        div()
            .id(SharedString::from(format!("fork-badge-{row_key}")))
            .flex_none()
            .mt(px(super::sidebar_glyph_top(STATUS_BADGE_HEIGHT)))
            .h(px(STATUS_BADGE_HEIGHT))
            .px(px(STATUS_BADGE_PADDING_X))
            .flex()
            .items_center()
            .gap(px(BADGE_GLYPH_GAP))
            .text_size(crate::ui_primitives::BODY)
            .line_height(px(STATUS_BADGE_HEIGHT))
            .font_features(super::tabular_numerals())
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .text_color(ink.text),
        SharedString::from(format!("fork-badge-group-{row_key}")),
        STATUS_BADGE_RADIUS,
        ink.fill,
        None,
    )
    .when_some(ink.outline, |pill, outline| {
        pill.child(crate::ui_primitives::squircle::squircle_border(
            STATUS_BADGE_RADIUS,
            px(BADGE_OUTLINE_STROKE),
            outline,
        ))
    })
    .child(render_badge_glyph(badge.glyph(), ink.text))
    .child(badge_label(badge, count));
    div()
        .id(SharedString::from(format!("lane-{row_key}")))
        .flex_none()
        .h(px(super::SIDEBAR_ROW_LINE_HEIGHT))
        .flex()
        .flex_row()
        .items_start()
        .justify_end()
        .aria_label(tooltip.clone())
        .delayed_tooltip(crate::ui_primitives::text_tooltip(tooltip))
        .debug_selector(move || badge.selector())
        .child(pill)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::super::sidebar_agent_summary;
    use super::*;
    use crate::ai_types::{AgentSession, AgentState};

    fn dark() -> crate::theme::UiColors {
        crate::theme::UiColors {
            base: gpui::black(),
            ..crate::theme::ui_colors()
        }
    }

    fn light() -> crate::theme::UiColors {
        crate::theme::UiColors {
            base: gpui::white(),
            ..crate::theme::ui_colors()
        }
    }

    fn ranked(dot: Option<Dot>, rank: AgentRank) -> Ranked {
        Ranked {
            dot,
            rank,
            tool: TerminalAgent::ClaudeCode,
            remembered: false,
            resumed: false,
        }
    }

    fn word_of(dot: Dot, remembered: bool) -> &'static str {
        Badge {
            dot,
            remembered,
            resumed: false,
        }
        .word()
    }

    #[test]
    fn pick_follows_the_dot_order_not_paneflows() {
        let unread_green = (Some(Badge::live(Dot::Done)), AgentRank::Done);
        let blue = (Some(Badge::live(Dot::Working)), AgentRank::Working);
        assert!(
            AgentRank::Done < AgentRank::Working,
            "PaneFlow puts Done first"
        );
        for sessions in [[unread_green, blue], [blue, unread_green]] {
            assert_eq!(
                pick(&sessions),
                Some(Pick::Dot {
                    badge: Badge::live(Dot::Working),
                    rank: AgentRank::Working
                })
            );
        }
    }

    #[test]
    fn pick_purple_beats_green_and_loses_to_blue() {
        let purple = (Some(Badge::live(Dot::Background)), AgentRank::Working);
        let green = (Some(Badge::live(Dot::Done)), AgentRank::Done);
        let blue = (Some(Badge::live(Dot::Working)), AgentRank::Working);
        assert_eq!(
            pick(&[green, purple]),
            Some(Pick::Dot {
                badge: Badge::live(Dot::Background),
                rank: AgentRank::Working
            })
        );
        assert_eq!(
            pick(&[purple, blue]),
            Some(Pick::Dot {
                badge: Badge::live(Dot::Working),
                rank: AgentRank::Working
            })
        );
    }

    #[test]
    fn pick_lets_another_agents_need_you_win_over_a_working_dot() {
        let codex_blocked = (None, AgentRank::Blocked);
        let claude_working = (Some(Badge::live(Dot::Working)), AgentRank::Working);
        assert_eq!(
            pick(&[claude_working, codex_blocked]),
            Some(Pick::Other(AgentRank::Blocked))
        );
    }

    #[test]
    fn pick_prefers_the_dot_on_a_tie() {
        let codex_blocked = (None, AgentRank::Blocked);
        let claude_waiting = (Some(Badge::live(Dot::Waiting)), AgentRank::Blocked);
        for sessions in [
            [codex_blocked, claude_waiting],
            [claude_waiting, codex_blocked],
        ] {
            assert!(matches!(
                pick(&sessions),
                Some(Pick::Dot {
                    badge: Badge {
                        dot: Dot::Waiting,
                        ..
                    },
                    ..
                })
            ));
        }
        assert_eq!(
            pick(&[
                (None, AgentRank::Idle),
                (Some(Badge::live(Dot::New)), AgentRank::Idle)
            ]),
            Some(Pick::Dot {
                badge: Badge::live(Dot::New),
                rank: AgentRank::Idle
            }),
            "an idle agent ties with a white dot"
        );
    }

    #[test]
    fn pick_ignores_idle_other_agents() {
        assert_eq!(pick(&[(None, AgentRank::Idle)]), None);
        assert_eq!(pick(&[]), None);
        assert_eq!(pick(&[(None, AgentRank::NoStatus)]), None);
        assert_eq!(
            pick(&[
                (None, AgentRank::NoStatus),
                (Some(Badge::live(Dot::New)), AgentRank::Idle)
            ]),
            Some(Pick::Dot {
                badge: Badge::live(Dot::New),
                rank: AgentRank::Idle
            }),
            "no status ranks below every dot"
        );
    }

    #[test]
    fn a_dot_summary_counts_the_sessions_of_its_dot_and_marks_only_an_idle_winner() {
        let unread_green = ranked(Some(Dot::Done), AgentRank::Done);
        let seen_green = ranked(Some(Dot::Done), AgentRank::Idle);
        let white = ranked(Some(Dot::New), AgentRank::Idle);
        assert_eq!(
            summary(&[seen_green, white, unread_green], 0),
            Some(Some(SidebarAgentSummary {
                state: SidebarAgentState::Finished,
                count: 2,
                tint: None,
                fork: Some(ForkMark {
                    badge: Badge::live(Dot::Done),
                    idle: false
                }),
            })),
            "the unread green wins its tie and keeps PaneFlow's Done state"
        );
        assert_eq!(
            summary(&[seen_green, white], 0)
                .flatten()
                .and_then(|summary| summary.fork),
            Some(ForkMark {
                badge: Badge::live(Dot::Done),
                idle: true
            })
        );
        assert_eq!(
            summary(&[ranked(Some(Dot::Background), AgentRank::Working)], 0)
                .flatten()
                .map(|summary| (summary.state, summary.fork)),
            Some((
                SidebarAgentState::Thinking,
                Some(ForkMark {
                    badge: Badge::live(Dot::Background),
                    idle: false
                })
            ))
        );
        assert_eq!(
            summary(&[white], 1),
            Some(Some(SidebarAgentSummary {
                state: SidebarAgentState::Finished,
                count: 1,
                tint: None,
                fork: None,
            })),
            "an unread result without a live session is another agent's Done"
        );
        assert_eq!(
            summary(&[ranked(None, AgentRank::Blocked), white], 0),
            Some(Some(SidebarAgentSummary {
                state: SidebarAgentState::NeedsInput,
                count: 1,
                tint: None,
                fork: None,
            }))
        );
        assert_eq!(
            summary(&[ranked(None, AgentRank::Blocked)], 1),
            None,
            "a row without a dot is left to PaneFlow"
        );
    }

    fn codex() -> TerminalAgent {
        TerminalAgent::from_binary("codex").expect("codex runtime")
    }

    fn amp() -> TerminalAgent {
        TerminalAgent::from_binary("amp").expect("amp runtime")
    }

    fn agent(
        tool: TerminalAgent,
        state: AgentState,
        surface_id: u64,
        dot: Option<Dot>,
    ) -> AgentSession {
        let mut session = AgentSession::new(tool, state);
        session.surface_id = Some(surface_id);
        session.program_status_capable = true;
        session.fork_dot = dot;
        session
    }

    fn badge(state: SidebarAgentState, count: usize, tint: Option<u32>) -> SidebarAgentSummary {
        SidebarAgentSummary {
            state,
            count,
            tint,
            fork: None,
        }
    }

    #[test]
    fn another_agent_at_work_outranks_a_claude_unread_green() {
        let unread_green = agent(
            TerminalAgent::ClaudeCode,
            AgentState::Finished,
            2,
            Some(Dot::Done),
        );
        for tool in [codex(), amp()] {
            let working = agent(tool, AgentState::Thinking, 1, None);
            assert_eq!(
                sidebar_agent_summary([&working, &unread_green], [Some(2)]),
                Some(badge(SidebarAgentState::Thinking, 1, tool.accent())),
                "{}",
                tool.display_name()
            );
        }
        assert!(amp().accent().is_some());
    }

    #[test]
    fn a_row_without_a_dot_keeps_paneflows_own_summary() {
        let codex_working = agent(codex(), AgentState::Thinking, 1, None);
        let codex_finished = agent(codex(), AgentState::Finished, 2, None);
        let codex_waiting = agent(codex(), AgentState::WaitingForInput, 3, None);
        let amp_working = agent(amp(), AgentState::Thinking, 4, None);
        let other_amp_working = agent(amp(), AgentState::Thinking, 5, None);
        assert_eq!(
            sidebar_agent_summary([&codex_working, &codex_finished], [Some(2)]),
            Some(badge(SidebarAgentState::Finished, 1, None)),
            "PaneFlow's own order puts an unread Done before Working"
        );
        assert_eq!(
            sidebar_agent_summary([&codex_working, &amp_working], []),
            Some(badge(SidebarAgentState::Thinking, 2, None))
        );
        assert_eq!(
            sidebar_agent_summary([&amp_working, &other_amp_working], []),
            Some(badge(SidebarAgentState::Thinking, 2, amp().accent()))
        );
        assert_eq!(
            sidebar_agent_summary([&amp_working, &codex_waiting], [None]),
            Some(badge(SidebarAgentState::NeedsInput, 1, None))
        );
        assert_eq!(sidebar_agent_summary([&codex_finished], []), None);
        assert_eq!(
            sidebar_agent_summary(std::iter::empty(), [None, None]),
            Some(badge(SidebarAgentState::Finished, 2, None))
        );
    }

    #[test]
    fn an_unseen_result_beats_a_seen_green() {
        let seen_green = agent(
            TerminalAgent::ClaudeCode,
            AgentState::Finished,
            1,
            Some(Dot::Done),
        );
        assert_eq!(
            sidebar_agent_summary([&seen_green], [None]),
            Some(badge(SidebarAgentState::Finished, 1, None)),
            "an unread result without a live session"
        );
        let codex_unread = agent(codex(), AgentState::Finished, 2, None);
        assert_eq!(
            sidebar_agent_summary([&seen_green, &codex_unread], [Some(2)]),
            Some(badge(SidebarAgentState::Finished, 1, None)),
            "another agent's unread Done"
        );
    }

    #[test]
    fn a_claude_unread_green_beats_another_agents_done() {
        let unread_green = agent(
            TerminalAgent::ClaudeCode,
            AgentState::Finished,
            1,
            Some(Dot::Done),
        );
        let codex_unread = agent(codex(), AgentState::Finished, 2, None);
        for sessions in [
            [&unread_green, &codex_unread],
            [&codex_unread, &unread_green],
        ] {
            assert_eq!(
                sidebar_agent_summary(sessions, [Some(1), Some(2)]),
                Some(SidebarAgentSummary {
                    state: SidebarAgentState::Finished,
                    count: 1,
                    tint: None,
                    fork: Some(ForkMark {
                        badge: Badge::live(Dot::Done),
                        idle: false
                    }),
                })
            );
        }
    }

    #[test]
    fn every_dot_has_its_own_ink_and_the_white_and_yellow_dots_keep_an_outline_on_light() {
        for ui in [dark(), light()] {
            let fills: std::collections::HashSet<String> = Dot::ALL
                .into_iter()
                .map(|dot| format!("{:?}", dot_ink(dot, ui).fill))
                .collect();
            assert_eq!(fills.len(), Dot::ALL.len());
            assert_eq!(dot_ink(Dot::Error, ui).fill, ui.agent_error);
        }
        for dot in Dot::ALL {
            assert_eq!(dot_ink(dot, dark()).outline, None, "{dot:?} on dark");
        }
        for dot in [Dot::New, Dot::Waiting] {
            let ink = dot_ink(dot, light());
            assert!(ink.outline.is_some(), "{dot:?} on light");
            assert_eq!(ink.text(), ink.outline.unwrap_or(ink.fill));
        }
    }

    #[test]
    fn every_badge_has_its_word() {
        for (dot, word) in [
            (Dot::Waiting, "Needs you"),
            (Dot::Error, "Error"),
            (Dot::Working, "Working"),
            (Dot::Background, "Background"),
            (Dot::Done, "Done"),
            (Dot::New, "Idle"),
        ] {
            assert_eq!(word_of(dot, false), word, "{dot:?} live");
        }
        for (dot, word) in [
            (Dot::Waiting, "Needs you"),
            (Dot::Error, "Error"),
            (Dot::Done, "Done"),
            (Dot::New, "Idle"),
            (Dot::Working, "Stopped"),
            (Dot::Background, "Stopped"),
        ] {
            assert_eq!(word_of(dot, true), word, "{dot:?} remembered");
        }
    }

    #[test]
    fn only_a_remembered_working_or_background_badge_is_stopped() {
        for dot in Dot::ALL {
            assert!(!Badge::live(dot).stopped(), "{dot:?} live");
            assert_eq!(
                Badge::remembered(dot).stopped(),
                matches!(dot, Dot::Working | Dot::Background),
                "{dot:?} remembered"
            );
        }
    }

    #[test]
    fn remembered_badges_explain_the_restart_in_their_tooltip() {
        for (dot, tooltip) in [
            (
                Dot::Waiting,
                "Needed you before the restart; resumes when you open this tab",
            ),
            (
                Dot::Error,
                "Error before the restart; resumes when you open this tab",
            ),
            (
                Dot::Done,
                "Done before the restart; resumes when you open this tab",
            ),
            (
                Dot::New,
                "Idle before the restart; resumes when you open this tab",
            ),
            (
                Dot::Working,
                "Was working when PaneFlow stopped; resumes when you open this tab",
            ),
            (
                Dot::Background,
                "Was running a background task when PaneFlow stopped; resumes when you open this tab",
            ),
        ] {
            assert_eq!(Badge::remembered(dot).tooltip(), tooltip, "{dot:?}");
            assert_eq!(Badge::live(dot).tooltip(), dot.tooltip(), "{dot:?} live");
        }
    }

    #[test]
    fn a_badge_label_carries_the_count_after_a_middle_dot() {
        assert_eq!(badge_label(Badge::live(Dot::Error), 2), "Error \u{b7} 2");
        assert_eq!(badge_label(Badge::live(Dot::Done), 1), "Done");
        assert_eq!(
            badge_label(Badge::remembered(Dot::Working), 3),
            "Stopped \u{b7} 3"
        );
    }

    #[test]
    fn live_badges_fill_and_remembered_badges_outline() {
        let hex = |value: u32| gpui::Hsla::from(rgb(value));
        let live = Badge::live(Dot::Done);
        assert_eq!(
            badge_ink(live, dark()),
            BadgeInk {
                text: hex(DONE_DARK),
                fill: Some(hex(DONE_DARK).opacity(0.16)),
                outline: None,
            }
        );
        assert_eq!(
            badge_ink(live, light()),
            BadgeInk {
                text: hex(DONE_LIGHT),
                fill: Some(hex(DONE_LIGHT).opacity(0.08)),
                outline: None,
            }
        );
        for ui in [dark(), light()] {
            let ink = badge_ink(Badge::remembered(Dot::Done), ui);
            assert_eq!(ink.fill, None);
            assert_eq!(ink.outline, Some(ink.text));
        }
    }

    #[test]
    fn glyphs_follow_live_remembered_and_stopped() {
        assert_eq!(Badge::live(Dot::Working).glyph(), BadgeGlyph::Dot);
        assert_eq!(Badge::remembered(Dot::Done).glyph(), BadgeGlyph::Ring);
        assert_eq!(Badge::remembered(Dot::Working).glyph(), BadgeGlyph::Warning);
    }

    #[test]
    fn selectors_name_the_wire_word_and_the_kind() {
        assert_eq!(Badge::live(Dot::Done).selector(), "fork-dot-done");
        assert_eq!(
            Badge::remembered(Dot::Done).selector(),
            "fork-dot-done-remembered"
        );
        assert_eq!(
            Badge::remembered(Dot::Working).selector(),
            "fork-dot-working-stopped"
        );
    }

    #[test]
    fn pick_prefers_a_live_dot_over_a_remembered_one_of_the_same_level() {
        let live = (Some(Badge::live(Dot::Done)), AgentRank::Done);
        let remembered = (Some(Badge::remembered(Dot::Done)), AgentRank::Done);
        for sessions in [[live, remembered], [remembered, live]] {
            assert_eq!(
                pick(&sessions),
                Some(Pick::Dot {
                    badge: Badge::live(Dot::Done),
                    rank: AgentRank::Done
                })
            );
        }
        let remembered_error = (Some(Badge::remembered(Dot::Error)), AgentRank::Errored);
        assert_eq!(
            pick(&[live, remembered_error]),
            Some(Pick::Dot {
                badge: Badge::remembered(Dot::Error),
                rank: AgentRank::Errored
            }),
            "a more urgent remembered badge still wins"
        );
    }

    #[test]
    fn the_summary_mark_carries_the_winners_remembered_flag() {
        let remembered_waiting = Ranked {
            remembered: true,
            ..ranked(Some(Dot::Waiting), AgentRank::Blocked)
        };
        let live_done = ranked(Some(Dot::Done), AgentRank::Done);
        let decided = summary(&[live_done, remembered_waiting], 0)
            .flatten()
            .and_then(|summary| summary.fork);
        assert_eq!(
            decided,
            Some(ForkMark {
                badge: Badge::remembered(Dot::Waiting),
                idle: false
            })
        );
        let decided = summary(&[remembered_waiting, remembered_waiting], 0)
            .flatten()
            .map(|summary| summary.count);
        assert_eq!(decided, Some(2));
    }

    #[test]
    fn a_live_session_yields_a_live_badge() {
        let session = agent(
            TerminalAgent::ClaudeCode,
            AgentState::Thinking,
            1,
            Some(Dot::Working),
        );
        assert_eq!(Badge::of_session(&session), Some(Badge::live(Dot::Working)));
        let plain = agent(codex(), AgentState::Thinking, 2, None);
        assert_eq!(Badge::of_session(&plain), None);
        assert_eq!(
            Ranked::of(&session, AgentRank::Working),
            Ranked {
                dot: Some(Dot::Working),
                rank: AgentRank::Working,
                tool: TerminalAgent::ClaudeCode,
                remembered: false,
                resumed: false
            }
        );
    }

    fn remembered_session_of(dot: Dot, surface: u64) -> AgentSession {
        crate::app::fork_resume::remembered_session(
            &paneflow_config::schema::AgentSessionRef {
                runtime: "com.anthropic.claude-code".to_string(),
                id: format!("00000000-0000-4000-8000-{surface:012}"),
                cwd: Some("/repo".to_string()),
            },
            Some(dot),
            surface,
        )
        .expect("a Claude conversation is remembered")
    }

    fn empty_workspace() -> crate::workspace::Workspace {
        crate::workspace::Workspace::empty_with_cwd_and_id(1, "paneflow", std::path::PathBuf::new())
    }

    #[test]
    fn remembered_sessions_rank_by_their_dot() {
        for (dot, rank) in [
            (Some(Dot::Waiting), AgentRank::Blocked),
            (Some(Dot::Error), AgentRank::Errored),
            (Some(Dot::Done), AgentRank::Done),
            (Some(Dot::Working), AgentRank::Working),
            (Some(Dot::Background), AgentRank::Working),
            (Some(Dot::New), AgentRank::Idle),
            (None, AgentRank::NoStatus),
        ] {
            assert_eq!(remembered_rank(dot), rank, "{dot:?}");
            let mut session = AgentSession::new(TerminalAgent::ClaudeCode, AgentState::Finished);
            session.fork_dot = dot;
            session.fork_remembered = true;
            assert_eq!(AgentRank::of(&session, false), rank, "{dot:?} on a session");
            assert_eq!(
                AgentRank::of(&session, true),
                rank,
                "{dot:?} even when unread"
            );
        }
    }

    #[test]
    fn a_remembered_session_yields_a_remembered_badge() {
        let session = remembered_session_of(Dot::Working, 3);
        assert_eq!(
            Badge::of_session(&session),
            Some(Badge::remembered(Dot::Working))
        );
        assert_eq!(
            Ranked::of(&session, AgentRank::Working),
            Ranked {
                dot: Some(Dot::Working),
                rank: AgentRank::Working,
                tool: TerminalAgent::ClaudeCode,
                remembered: true,
                resumed: false
            }
        );
    }

    #[test]
    fn a_count_joins_live_and_remembered_badges_with_the_same_word() {
        let remembered = |dot, rank| Ranked {
            remembered: true,
            ..ranked(Some(dot), rank)
        };
        let count_of = |sessions: &[Ranked]| {
            summary(sessions, 0)
                .flatten()
                .map(|summary| (summary.count, summary.fork.map(|mark| mark.badge)))
        };
        assert_eq!(
            count_of(&[
                ranked(Some(Dot::Done), AgentRank::Done),
                remembered(Dot::Done, AgentRank::Done)
            ]),
            Some((2, Some(Badge::live(Dot::Done))))
        );
        assert_eq!(
            count_of(&[
                ranked(Some(Dot::Working), AgentRank::Working),
                remembered(Dot::Working, AgentRank::Working)
            ]),
            Some((1, Some(Badge::live(Dot::Working)))),
            "Working and Stopped stay apart"
        );
    }

    #[test]
    fn a_stopped_winner_never_says_thinking_but_keeps_its_working_group() {
        use super::super::status_groups::tab_group_status;
        use crate::app::pull_request::PrState;
        let open_pr = Some(PullRequest {
            number: 7,
            state: PrState::Open,
        });
        for dot in [Dot::Working, Dot::Background] {
            let stopped = Ranked {
                remembered: true,
                ..ranked(Some(dot), AgentRank::Working)
            };
            let decided = summary(&[stopped], 0)
                .flatten()
                .expect("a stopped badge is drawn");
            assert_ne!(
                decided.state,
                SidebarAgentState::Thinking,
                "{dot:?}: Thinking is upstream's working-now signal"
            );
            assert_eq!(
                decided.fork,
                Some(ForkMark {
                    badge: Badge::remembered(dot),
                    idle: false
                })
            );
            assert_eq!(
                tab_group_status(Some(decided)),
                AgentGroupStatus::Working,
                "{dot:?}"
            );
            assert!(!yields_to_pull_request(decided, open_pr), "{dot:?}");
        }
        let live = summary(&[ranked(Some(Dot::Working), AgentRank::Working)], 0)
            .flatten()
            .expect("a live badge is drawn");
        assert_eq!(live.state, SidebarAgentState::Thinking);
        assert_eq!(tab_group_status(Some(live)), AgentGroupStatus::Working);
    }

    #[test]
    fn a_tab_row_shows_the_remembered_badge_of_its_waiting_pane() {
        let mut workspace = empty_workspace();
        workspace.fork_waiting.insert(
            crate::app::fork_resume::fork_waiting_key(7),
            remembered_session_of(Dot::Done, 7),
        );
        assert!(workspace.agent_sessions.is_empty());
        assert_eq!(
            super::super::meta::tab_row_agent_summary(
                super::super::meta::TreeStatus::Shown,
                &workspace,
                &std::collections::HashSet::from([7u64]),
            ),
            Some(SidebarAgentSummary {
                state: SidebarAgentState::Finished,
                count: 1,
                tint: None,
                fork: Some(ForkMark {
                    badge: Badge::remembered(Dot::Done),
                    idle: false
                }),
            })
        );
        assert_eq!(
            super::super::meta::tab_row_agent_summary(
                super::super::meta::TreeStatus::Shown,
                &workspace,
                &std::collections::HashSet::from([8u64]),
            ),
            None,
            "another tab does not show it"
        );
    }

    #[test]
    fn a_folded_project_ranks_a_remembered_waiting_over_a_live_done() {
        let mut workspace = empty_workspace();
        workspace.agent_sessions.insert(
            1,
            agent(
                TerminalAgent::ClaudeCode,
                AgentState::Finished,
                5,
                Some(Dot::Done),
            ),
        );
        workspace.fork_waiting.insert(
            crate::app::fork_resume::fork_waiting_key(9),
            remembered_session_of(Dot::Waiting, 9),
        );
        assert_eq!(
            super::super::meta::folder_row_agent_summary(
                super::super::meta::TreeStatus::Shown,
                &workspace,
                false,
            ),
            Some(SidebarAgentSummary {
                state: SidebarAgentState::NeedsInput,
                count: 1,
                tint: None,
                fork: Some(ForkMark {
                    badge: Badge::remembered(Dot::Waiting),
                    idle: false
                }),
            })
        );
    }

    #[test]
    fn a_resumed_badge_says_what_was_lost() {
        for (dot, tooltip) in [
            (
                Dot::Waiting,
                "Needed you before the restart; the question was lost, so ask again",
            ),
            (
                Dot::Error,
                "Error before the restart; resumed and waiting for your next message",
            ),
            (
                Dot::Done,
                "Done before the restart; resumed and waiting for your next message",
            ),
            (
                Dot::Working,
                "Was working when PaneFlow stopped; resumed, tell Claude to continue",
            ),
            (
                Dot::Background,
                "Was running a background task when PaneFlow stopped; resumed, tell Claude to continue",
            ),
            (Dot::New, Dot::New.tooltip()),
        ] {
            let resumed = Badge {
                dot,
                remembered: true,
                resumed: true,
            };
            assert_eq!(resumed.tooltip(), tooltip, "{dot:?}");
        }
    }

    #[test]
    fn a_resumed_badge_keeps_its_word_and_outline() {
        for dot in Dot::ALL {
            let resumed = Badge {
                dot,
                remembered: true,
                resumed: true,
            };
            let remembered = Badge::remembered(dot);
            assert_eq!(resumed.word(), remembered.word(), "{dot:?}");
            assert_eq!(resumed.glyph(), remembered.glyph(), "{dot:?}");
            assert_eq!(resumed.stopped(), remembered.stopped(), "{dot:?}");
            for ui in [dark(), light()] {
                assert_eq!(badge_ink(resumed, ui), badge_ink(remembered, ui), "{dot:?}");
            }
        }
        let working = Badge {
            dot: Dot::Working,
            remembered: true,
            resumed: true,
        };
        assert_eq!(working.word(), "Stopped");
        assert!(!Badge::live(Dot::Done).resumed);
        assert!(!Badge::remembered(Dot::Done).resumed);

        let mut session = remembered_session_of(Dot::Waiting, 4);
        assert_eq!(
            Badge::of_session(&session),
            Some(Badge::remembered(Dot::Waiting))
        );
        session.fork_resumed = true;
        let resumed = Badge {
            dot: Dot::Waiting,
            remembered: true,
            resumed: true,
        };
        assert_eq!(Badge::of_session(&session), Some(resumed));
        assert_eq!(
            Ranked::of(&session, AgentRank::Blocked).badge(),
            Some(resumed)
        );
    }
}
