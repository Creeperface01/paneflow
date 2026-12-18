use std::cmp::Reverse;

use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb,
};
use paneflow_fork::Dot;

use super::agents::AgentRank;
use super::lane::Lane;
use super::{SIDEBAR_LANE_GLYPH_SIZE, SidebarAgentState, SidebarAgentSummary, lane_state};
use crate::agent_launcher::TerminalAgent;
use crate::app::pull_request::PullRequest;
use crate::ui_primitives::TooltipDelayExt;

const DOT_SIZE: f32 = 7.;
const DOT_GAP: f32 = 3.;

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
pub(super) enum Pick {
    Dot { dot: Dot, rank: AgentRank },
    Other(AgentRank),
}

impl Pick {
    fn of((dot, rank): (Option<Dot>, AgentRank)) -> Self {
        match dot {
            Some(dot) => Self::Dot { dot, rank },
            None => Self::Other(rank),
        }
    }

    fn urgency(self) -> (Option<Dot>, Reverse<AgentRank>, bool) {
        match self {
            Self::Dot { dot, rank } => (Some(dot), Reverse(rank), true),
            Self::Other(rank) => (other_agent_level(rank), Reverse(rank), false),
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

pub(super) fn pick(sessions: &[(Option<Dot>, AgentRank)]) -> Option<Pick> {
    sessions
        .iter()
        .copied()
        .map(Pick::of)
        .max_by_key(|pick| pick.urgency())
        .filter(|winner| !matches!(winner, Pick::Other(AgentRank::Idle | AgentRank::NoStatus)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ForkMark {
    pub dot: Dot,
    pub idle: bool,
}

pub(super) fn summary(
    sessions: &[(Option<Dot>, AgentRank, TerminalAgent)],
    unclaimed_results: usize,
) -> Option<Option<SidebarAgentSummary>> {
    if sessions.iter().all(|(dot, _, _)| dot.is_none()) {
        return None;
    }
    let unclaimed = std::iter::repeat_n((None, AgentRank::Done), unclaimed_results);
    let ranked: Vec<_> = sessions
        .iter()
        .map(|&(dot, rank, _)| (dot, rank))
        .chain(unclaimed)
        .collect();
    Some(match pick(&ranked) {
        Some(Pick::Dot { dot, rank }) => Some(dot_summary(&ranked, dot, rank)),
        Some(Pick::Other(rank)) => other_agent_summary(&ranked, sessions, rank),
        None => None,
    })
}

fn dot_summary(
    ranked: &[(Option<Dot>, AgentRank)],
    dot: Dot,
    rank: AgentRank,
) -> SidebarAgentSummary {
    let shown = lane_state(rank);
    SidebarAgentSummary {
        state: shown.unwrap_or(SidebarAgentState::Finished),
        count: ranked.iter().filter(|(held, _)| *held == Some(dot)).count(),
        tint: None,
        fork: Some(ForkMark {
            dot,
            idle: shown.is_none(),
        }),
    }
}

fn other_agent_summary(
    ranked: &[(Option<Dot>, AgentRank)],
    sessions: &[(Option<Dot>, AgentRank, TerminalAgent)],
    rank: AgentRank,
) -> Option<SidebarAgentSummary> {
    Some(SidebarAgentSummary {
        state: lane_state(rank)?,
        count: ranked
            .iter()
            .filter(|&&(dot, held)| dot.is_none() && held == rank)
            .count(),
        tint: (rank == AgentRank::Working)
            .then(|| working_tint(sessions))
            .flatten(),
        fork: None,
    })
}

fn working_tint(sessions: &[(Option<Dot>, AgentRank, TerminalAgent)]) -> Option<u32> {
    let mut tools = sessions
        .iter()
        .filter(|(_, rank, _)| *rank == AgentRank::Working)
        .map(|&(_, _, tool)| tool);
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

pub(super) fn yields_to_pull_request(
    summary: SidebarAgentSummary,
    pull_request: Option<PullRequest>,
) -> bool {
    is_idle_mark(Some(summary)) && super::lane::infer_lane(None, pull_request).is_some()
}

pub(super) fn lane_dot(lane: Lane) -> Option<(Dot, usize)> {
    match lane {
        Lane::Agent(SidebarAgentSummary {
            fork: Some(mark),
            count,
            ..
        }) => Some((mark.dot, count)),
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

pub(super) fn render_dot(
    dot: Dot,
    count: usize,
    row_key: &str,
    ui: crate::theme::UiColors,
) -> AnyElement {
    let ink = dot_ink(dot, ui);
    let tooltip = SharedString::from(dot.tooltip());
    let circle = div()
        .flex_none()
        .size(px(DOT_SIZE))
        .rounded_full()
        .bg(ink.fill)
        .when_some(ink.outline, |circle, outline| {
            circle.border_1().border_color(outline)
        });
    let glyph = div()
        .size(px(SIDEBAR_LANE_GLYPH_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(circle);
    div()
        .id(SharedString::from(format!("lane-{row_key}")))
        .flex_none()
        .h(px(super::SIDEBAR_ROW_LINE_HEIGHT))
        .flex()
        .flex_row()
        .items_start()
        .justify_end()
        .gap(px(DOT_GAP))
        .text_size(crate::ui_primitives::LABEL_XS)
        .line_height(px(super::SIDEBAR_ROW_LINE_HEIGHT))
        .font_features(super::tabular_numerals())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(ink.text())
        .aria_label(tooltip.clone())
        .delayed_tooltip(crate::ui_primitives::text_tooltip(tooltip))
        .debug_selector(move || format!("fork-dot-{}", dot.wire()))
        .child(
            div()
                .flex_none()
                .mt(px(super::sidebar_lane_glyph_top()))
                .child(glyph),
        )
        .when(count > 1, |slot| {
            let label_axis = super::sidebar_text_ink_axis(
                crate::ui_primitives::LABEL_XS.as_f32(),
                super::GEIST_CAP_HEIGHT_EM,
            );
            let drop = (super::sidebar_lane_glyph_center() - label_axis).round();
            slot.child(div().relative().top(px(drop)).child(count.to_string()))
        })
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

    #[test]
    fn pick_follows_the_dot_order_not_paneflows() {
        let unread_green = (Some(Dot::Done), AgentRank::Done);
        let blue = (Some(Dot::Working), AgentRank::Working);
        assert!(
            AgentRank::Done < AgentRank::Working,
            "PaneFlow puts Done first"
        );
        for sessions in [[unread_green, blue], [blue, unread_green]] {
            assert_eq!(
                pick(&sessions),
                Some(Pick::Dot {
                    dot: Dot::Working,
                    rank: AgentRank::Working
                })
            );
        }
    }

    #[test]
    fn pick_purple_beats_green_and_loses_to_blue() {
        let purple = (Some(Dot::Background), AgentRank::Working);
        let green = (Some(Dot::Done), AgentRank::Done);
        let blue = (Some(Dot::Working), AgentRank::Working);
        assert_eq!(
            pick(&[green, purple]),
            Some(Pick::Dot {
                dot: Dot::Background,
                rank: AgentRank::Working
            })
        );
        assert_eq!(
            pick(&[purple, blue]),
            Some(Pick::Dot {
                dot: Dot::Working,
                rank: AgentRank::Working
            })
        );
    }

    #[test]
    fn pick_lets_another_agents_need_you_win_over_a_working_dot() {
        let codex_blocked = (None, AgentRank::Blocked);
        let claude_working = (Some(Dot::Working), AgentRank::Working);
        assert_eq!(
            pick(&[claude_working, codex_blocked]),
            Some(Pick::Other(AgentRank::Blocked))
        );
    }

    #[test]
    fn pick_prefers_the_dot_on_a_tie() {
        let codex_blocked = (None, AgentRank::Blocked);
        let claude_waiting = (Some(Dot::Waiting), AgentRank::Blocked);
        for sessions in [
            [codex_blocked, claude_waiting],
            [claude_waiting, codex_blocked],
        ] {
            assert!(matches!(
                pick(&sessions),
                Some(Pick::Dot {
                    dot: Dot::Waiting,
                    ..
                })
            ));
        }
        assert_eq!(
            pick(&[(None, AgentRank::Idle), (Some(Dot::New), AgentRank::Idle)]),
            Some(Pick::Dot {
                dot: Dot::New,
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
                (Some(Dot::New), AgentRank::Idle)
            ]),
            Some(Pick::Dot {
                dot: Dot::New,
                rank: AgentRank::Idle
            }),
            "no status ranks below every dot"
        );
    }

    #[test]
    fn a_dot_summary_counts_the_sessions_of_its_dot_and_marks_only_an_idle_winner() {
        let claude = TerminalAgent::ClaudeCode;
        let unread_green = (Some(Dot::Done), AgentRank::Done, claude);
        let seen_green = (Some(Dot::Done), AgentRank::Idle, claude);
        let white = (Some(Dot::New), AgentRank::Idle, claude);
        assert_eq!(
            summary(&[seen_green, white, unread_green], 0),
            Some(Some(SidebarAgentSummary {
                state: SidebarAgentState::Finished,
                count: 2,
                tint: None,
                fork: Some(ForkMark {
                    dot: Dot::Done,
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
                dot: Dot::Done,
                idle: true
            })
        );
        assert_eq!(
            summary(&[(Some(Dot::Background), AgentRank::Working, claude)], 0)
                .flatten()
                .map(|summary| (summary.state, summary.fork)),
            Some((
                SidebarAgentState::Thinking,
                Some(ForkMark {
                    dot: Dot::Background,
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
            summary(&[(None, AgentRank::Blocked, claude), white], 0),
            Some(Some(SidebarAgentSummary {
                state: SidebarAgentState::NeedsInput,
                count: 1,
                tint: None,
                fork: None,
            }))
        );
        assert_eq!(
            summary(&[(None, AgentRank::Blocked, claude)], 1),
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
                        dot: Dot::Done,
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
}
