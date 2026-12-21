use std::collections::HashSet;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px, svg,
};
use paneflow_fork::jira::{JiraIssue, StatusCategory, first_message};
use paneflow_fork::{JiraKey, LinkValue};

use crate::app::constants::{
    cockpit_chrome_background, sidebar_finished_color, sidebar_tab_hover_background,
};
use crate::app::fork_claude_tab::ClaudeStart;
use crate::app::pull_request::PrState;
use crate::pane_drag::DragPreview;
use crate::settings::components::secondary_button;
use crate::sidebar_title::clean_sidebar_title;
use crate::theme::UiColors;
use crate::ui_primitives::{
    AccessibleControlExt, AnimatedHover, AnimatedHoverExt, BODY, BODY_EMPHASIS, FilterFieldGlyph,
    FilterFieldShape, FilterFieldStyle, LABEL_SM, LABEL_XS, TITLE, comet_spinner, filter_field,
    lerp_color, reduce_motion,
};
use crate::{
    PRIMARY_SIDEBAR_MIN_ANIMATION_DELTA, PaneFlowApp, SettingsSection, SidebarWidthAnimation,
    ToggleForkJiraRail,
};

pub(crate) const FORK_JIRA_RAIL_WIDTH: f32 = 300.0;

const TITLE_TEXT: &str = "My Jira issues";
pub(crate) const FILTER_LABEL: &str = "Filter issues";
const NOT_SET_UP: &str = "Connect Jira to see your issues.";
const OPEN_SETTINGS: &str = "Open Jira settings";
const NO_ISSUES: &str = "No unfinished issues assigned to you.";
const NO_MATCHING_ISSUES: &str = "No matching issues.";
const LOADING_ISSUES: &str = "Loading issues…";
const IN_A_TAB: &str = "● in a tab";
const OPEN_A_PROJECT: &str = "Open a project first.";
const ISSUE_ICON: &str = "icons/list-details.svg";
const REFRESH_ICON: &str = "icons/refresh.svg";

const HEADER_HEIGHT: f32 = 46.;
const HEADER_BUTTON_SIZE: f32 = 22.;
const HEADER_GLYPH_SIZE: f32 = 14.;
const SPINNER_SIZE: f32 = 12.;
const FILTER_HEIGHT: f32 = 28.;
const FILTER_GLYPH_SIZE: f32 = 13.;
const LOZENGE_HEIGHT: f32 = 16.;
const IN_PROGRESS_FILL: u32 = 0x4c9aff;
const IN_PROGRESS_INK_DARK: u32 = 0x85b8ff;
const IN_PROGRESS_INK_LIGHT: u32 = 0x0052cc;
const TODO_FILL_ALPHA: f32 = 0.10;
const IN_PROGRESS_FILL_ALPHA: f32 = 0.20;
const DONE_FILL_ALPHA: f32 = 0.16;

#[derive(Clone)]
pub(crate) struct ForkJiraIssueDrag {
    pub key: JiraKey,
    pub summary: SharedString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IssueTarget {
    Selected,
    Workspace(u64),
}

pub(crate) fn issue_title(key: &JiraKey, summary: &str) -> String {
    let line = summary.lines().next().unwrap_or_default();
    clean_sidebar_title(&format!("{} {line}", key.as_str()))
        .unwrap_or_else(|| key.as_str().to_string())
}

pub(crate) fn filter_issues<'a>(issues: &'a [JiraIssue], query: &str) -> Vec<&'a JiraIssue> {
    let query = query.trim().to_lowercase();
    issues
        .iter()
        .filter(|issue| {
            query.is_empty()
                || issue.key.as_str().to_lowercase().contains(&query)
                || issue.summary.to_lowercase().contains(&query)
        })
        .collect()
}

fn empty_rail_message(has_issues: bool, fetched: bool, refreshing: bool) -> Option<&'static str> {
    if has_issues {
        Some(NO_MATCHING_ISSUES)
    } else if fetched {
        Some(NO_ISSUES)
    } else if refreshing {
        Some(LOADING_ISSUES)
    } else {
        None
    }
}

fn rail_animation(from_width: f32, to_width: f32, now: Instant) -> Option<SidebarWidthAnimation> {
    ((from_width - to_width).abs() > PRIMARY_SIDEBAR_MIN_ANIMATION_DELTA && !reduce_motion())
        .then_some(SidebarWidthAnimation {
            from_width,
            to_width,
            started_at: now,
        })
}

fn is_light(ui: UiColors) -> bool {
    ui.base.l > 0.5
}

fn lozenge_colors(category: StatusCategory, ui: UiColors) -> (Hsla, Hsla) {
    match category {
        StatusCategory::InProgress => {
            let ink = if is_light(ui) {
                IN_PROGRESS_INK_LIGHT
            } else {
                IN_PROGRESS_INK_DARK
            };
            (
                Hsla::from(gpui::rgb(IN_PROGRESS_FILL)).opacity(IN_PROGRESS_FILL_ALPHA),
                gpui::rgb(ink).into(),
            )
        }
        StatusCategory::Done => {
            let green = PrState::Open.color(ui);
            (green.opacity(DONE_FILL_ALPHA), green)
        }
        StatusCategory::ToDo | StatusCategory::Unknown => {
            (ui.text.opacity(TODO_FILL_ALPHA), ui.muted)
        }
    }
}

fn header_button(id: &'static str, label: &'static str, ui: UiColors) -> AnimatedHover {
    let hover_background = sidebar_tab_hover_background();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(HEADER_BUTTON_SIZE))
        .rounded(px(5.))
        .text_size(TITLE)
        .text_color(ui.muted)
        .accessible_control(gpui::accesskit::Role::Button, label)
        .animated_hover(move |style, delta| {
            style
                .bg(lerp_color(
                    hover_background.opacity(0.0),
                    hover_background,
                    delta,
                ))
                .text_color(lerp_color(ui.muted, ui.text, delta));
        })
}

fn status_lozenge(issue: &JiraIssue, ui: UiColors) -> AnyElement {
    let (fill, ink) = lozenge_colors(issue.category, ui);
    div()
        .min_w_0()
        .h(px(LOZENGE_HEIGHT))
        .px(px(5.))
        .rounded(px(4.))
        .bg(fill)
        .text_color(ink)
        .text_size(LABEL_XS)
        .line_height(px(LOZENGE_HEIGHT))
        .font_weight(FontWeight::SEMIBOLD)
        .overflow_x_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(issue.status.clone())
        .into_any_element()
}

fn issue_row(
    issue: &JiraIssue,
    in_tab: bool,
    ui: UiColors,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover_background = sidebar_tab_hover_background();
    let drag = ForkJiraIssueDrag {
        key: issue.key.clone(),
        summary: SharedString::from(issue.summary.clone()),
    };
    let priority = issue
        .priority
        .as_deref()
        .map(str::trim)
        .filter(|priority| !priority.is_empty());
    let line = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .child(
            div()
                .flex_none()
                .text_size(BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ui.muted)
                .child(issue.key.as_str().to_string()),
        )
        .when_some(priority, |line, priority| {
            line.child(
                div()
                    .min_w_0()
                    .overflow_x_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(LABEL_SM)
                    .text_color(ui.muted)
                    .child(priority.to_string()),
            )
        })
        .when(in_tab, |line| {
            line.child(
                div()
                    .flex_none()
                    .text_size(LABEL_SM)
                    .text_color(sidebar_finished_color())
                    .child(IN_A_TAB),
            )
        })
        .child(div().flex_1())
        .when(!issue.status.trim().is_empty(), |line| {
            line.child(status_lozenge(issue, ui))
        });
    div()
        .id(SharedString::from(format!(
            "fork-jira-issue-{}",
            issue.key.as_str()
        )))
        .flex()
        .flex_col()
        .gap(px(1.))
        .mx(px(8.))
        .my(px(1.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .on_drag(drag, |drag, _offset, _window, cx| {
            cx.new(|_| DragPreview {
                title: SharedString::from(format!("{} {}", drag.key.as_str(), drag.summary)),
                icon: SharedString::from(ISSUE_ICON),
            })
        })
        .on_click(on_click)
        .animated_hover(move |style, delta| {
            style.bg(lerp_color(
                hover_background.opacity(0.0),
                hover_background,
                delta,
            ));
        })
        .child(line)
        .child(
            div()
                .min_w_0()
                .overflow_x_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(BODY_EMPHASIS)
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui.text)
                .child(issue.summary.clone()),
        )
        .into_any_element()
}

impl PaneFlowApp {
    pub(crate) fn handle_toggle_fork_jira_rail(
        &mut self,
        _: &ToggleForkJiraRail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filter = self
            .fork_jira
            .rail_filter_input
            .read(cx)
            .focus_handle
            .clone();
        let had_focus = filter.is_focused(window);
        self.fork_toggle_jira_rail(cx);
        if self.fork_jira.rail_open {
            if self.fork_jira_rail_set_up() {
                window.focus(&filter, cx);
            }
        } else if had_focus {
            self.focus_active_pane(window, cx);
        }
    }

    pub(crate) fn fork_toggle_jira_rail(&mut self, cx: &mut Context<Self>) {
        self.fork_set_jira_rail_open(!self.fork_jira.rail_open, cx);
    }

    pub(crate) fn fork_close_jira_rail(&mut self, cx: &mut Context<Self>) {
        self.fork_set_jira_rail_open(false, cx);
    }

    pub(crate) fn fork_set_jira_rail_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.fork_jira.rail_open == open {
            return;
        }
        if open {
            if self.agent_sessions.sessions_sidebar_open {
                self.close_sessions_sidebar(cx);
            }
            self.fork_jira
                .rail_filter_input
                .update(cx, |input, cx| input.clear(cx));
        }
        let now = Instant::now();
        let from_width = self.fork_jira_rail_width_at(now);
        let to_width = if open { FORK_JIRA_RAIL_WIDTH } else { 0. };
        self.fork_jira.rail_open = open;
        self.fork_jira.rail_animation = rail_animation(from_width, to_width, now);
        self.fork_jira_persist_ui(cx);
        if open {
            self.fork_refresh_jira_issues(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn fork_jira_rail_mounted(&self) -> bool {
        self.fork_jira.rail_open || self.fork_jira.rail_animation.is_some()
    }

    fn fork_jira_rail_width_at(&self, now: Instant) -> f32 {
        match self.fork_jira.rail_animation {
            Some(animation) => animation.width_at(now),
            None if self.fork_jira.rail_open => FORK_JIRA_RAIL_WIDTH,
            None => 0.,
        }
    }

    pub(crate) fn rendered_fork_jira_rail_width(&mut self, window: &mut Window) -> f32 {
        let now = Instant::now();
        if let Some(animation) = self.fork_jira.rail_animation {
            if animation.is_finished(now) {
                self.fork_jira.rail_animation = None;
            } else {
                window.request_animation_frame();
            }
        }
        self.fork_jira_rail_width_at(now)
    }

    pub(crate) fn render_fork_jira_rail(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = crate::theme::ui_colors();
        let theme = crate::theme::active_theme();
        let set_up = self.fork_jira_rail_set_up();
        let rail = div()
            .id("fork-jira-rail")
            .flex()
            .flex_col()
            .w(px(FORK_JIRA_RAIL_WIDTH))
            .flex_shrink_0()
            .h_full()
            .on_key_down(cx.listener(Self::fork_jira_rail_key_down))
            .bg(cockpit_chrome_background(
                theme.title_bar_background,
                self.cached_config.cockpit_chrome_material_enabled(),
            ))
            .child(self.fork_jira_rail_header(set_up, ui, cx));
        if !set_up {
            return rail
                .child(self.fork_jira_rail_not_set_up(ui, cx))
                .into_any_element();
        }
        rail.when_some(self.fork_jira.rail_error.as_deref(), |rail, error| {
            rail.child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .pb(px(6.))
                    .text_size(LABEL_SM)
                    .text_color(ui.muted)
                    .child(format!("Couldn't refresh: {error}")),
            )
        })
        .child(self.fork_jira_rail_filter(window, ui, cx))
        .child(self.fork_jira_rail_list(ui, cx))
        .into_any_element()
    }

    fn fork_jira_rail_header(
        &self,
        set_up: bool,
        ui: UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = if set_up {
            format!("{TITLE_TEXT} · {}", self.fork_jira.cache.issues.len())
        } else {
            TITLE_TEXT.to_string()
        };
        let refresh_glyph = if self.fork_jira.rail_refreshing {
            comet_spinner(px(SPINNER_SIZE), ui.muted)
        } else {
            svg()
                .size(px(HEADER_GLYPH_SIZE))
                .flex_none()
                .path(REFRESH_ICON)
                .text_color(ui.muted)
                .into_any_element()
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .h(px(HEADER_HEIGHT))
            .flex_none()
            .px(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui.text)
                    .child(title),
            )
            .when(set_up, |header| {
                header.child(
                    header_button("fork-jira-rail-refresh", "Refresh", ui)
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.fork_refresh_jira_issues(true, cx);
                            cx.stop_propagation();
                        }))
                        .child(refresh_glyph),
                )
            })
            .child(
                header_button("fork-jira-rail-close", "Close", ui)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        let filter = this
                            .fork_jira
                            .rail_filter_input
                            .read(cx)
                            .focus_handle
                            .clone();
                        let had_focus = filter.is_focused(window);
                        this.fork_close_jira_rail(cx);
                        if had_focus {
                            this.focus_active_pane(window, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .child("×"),
            )
            .into_any_element()
    }

    fn fork_jira_rail_not_set_up(&self, ui: UiColors, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .px(px(14.))
            .py(px(6.))
            .child(div().text_size(BODY).text_color(ui.muted).child(NOT_SET_UP))
            .child(secondary_button(
                "fork-jira-rail-settings",
                OPEN_SETTINGS,
                ui,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_settings_at(SettingsSection::ForkJira, window, cx);
                }),
            ))
            .into_any_element()
    }

    fn fork_jira_rail_filter(
        &self,
        window: &Window,
        ui: UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.fork_jira.rail_filter_input.clone();
        let focus = input.read(cx).focus_handle.clone();
        let has_query = !input.read(cx).value().is_empty();
        let style = FilterFieldStyle {
            glyph: FilterFieldGlyph::Search,
            shape: FilterFieldShape::Capsule,
            glyph_size: px(FILTER_GLYPH_SIZE),
            height: px(FILTER_HEIGHT),
            padding: px(10.),
            text_size: BODY,
        };
        let field = filter_field(
            "fork-jira-rail-filter",
            "fork-jira-rail-filter-clear",
            FILTER_LABEL,
            ui,
            style,
            focus.is_focused(window),
            has_query,
            true,
            None,
            input,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.fork_jira
                    .rail_filter_input
                    .update(cx, |input, cx| input.clear(cx));
                let focus = this
                    .fork_jira
                    .rail_filter_input
                    .read(cx)
                    .focus_handle
                    .clone();
                window.focus(&focus, cx);
            }),
        )
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus, cx);
            cx.stop_propagation();
        });
        div()
            .flex_none()
            .px(px(8.))
            .pb(px(6.))
            .child(field)
            .into_any_element()
    }

    fn fork_jira_rail_list(&self, ui: UiColors, cx: &mut Context<Self>) -> AnyElement {
        let query = self.fork_jira.rail_filter_input.read(cx).value();
        let issues = filter_issues(&self.fork_jira.cache.issues, &query);
        let list = div()
            .id("fork-jira-rail-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .pb(px(6.))
            .overflow_x_hidden()
            .overflow_y_scroll();
        if issues.is_empty() {
            let message = empty_rail_message(
                !self.fork_jira.cache.issues.is_empty(),
                self.fork_jira.cache.fetched_at.is_some(),
                self.fork_jira.rail_refreshing,
            );
            return list
                .when_some(message, |list, message| {
                    list.child(
                        div()
                            .px(px(14.))
                            .py(px(6.))
                            .text_size(BODY)
                            .text_color(ui.muted)
                            .child(message),
                    )
                })
                .into_any_element();
        }
        let in_tabs = self.fork_jira_keys_in_tabs(cx);
        list.children(issues.into_iter().map(|issue| {
            let key = issue.key.clone();
            let on_click = cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if event.click_count() == 1 {
                    this.fork_start_issue(&key, IssueTarget::Selected, window, cx);
                }
            });
            issue_row(issue, in_tabs.contains(&issue.key), ui, on_click)
        }))
        .into_any_element()
    }

    pub(crate) fn fork_start_issue(
        &mut self,
        key: &JiraKey,
        target: IssueTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws_idx = match target {
            IssueTarget::Selected => {
                if let Some(&(ws_idx, tab_idx)) = self.fork_tabs_with_jira_key(key, cx).first() {
                    self.clear_sidebar_selection(cx);
                    self.select_workspace_tab(ws_idx, tab_idx, window, cx);
                    return;
                }
                let Some(ws_idx) = self.shown_workspace_idx() else {
                    self.show_toast(OPEN_A_PROJECT, cx);
                    return;
                };
                ws_idx
            }
            IssueTarget::Workspace(id) => {
                let Some(ws_idx) = self.workspaces.iter().position(|ws| ws.id == id) else {
                    return;
                };
                ws_idx
            }
        };
        let summary = self.fork_issue_summary(key);
        let start = ClaudeStart {
            message: first_message(&self.fork_jira.settings.first_message, key, &summary),
            title: issue_title(key, &summary),
            link: LinkValue::Jira(key.clone()),
        };
        self.open_claude_tab_with(ws_idx, start, window, cx);
    }

    fn fork_issue_summary(&self, key: &JiraKey) -> String {
        self.fork_jira
            .cache
            .issues
            .iter()
            .find(|issue| issue.key == *key)
            .or_else(|| self.fork_jira_detail(key))
            .map(|issue| issue.summary.clone())
            .unwrap_or_default()
    }

    fn fork_jira_keys_in_tabs(&self, cx: &App) -> HashSet<JiraKey> {
        let mut keys = HashSet::new();
        for ws in &self.workspaces {
            for tab in ws.tabs() {
                keys.extend(self.fork_tab_links(ws, tab, cx).jira);
            }
        }
        keys
    }

    fn fork_jira_rail_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            self.fork_close_jira_rail(cx);
            self.focus_active_pane(window, cx);
            cx.stop_propagation();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(key: &str, summary: &str) -> JiraIssue {
        JiraIssue {
            key: JiraKey::parse(key).expect("key"),
            summary: summary.to_string(),
            status: "To Do".to_string(),
            category: StatusCategory::ToDo,
            priority: None,
        }
    }

    #[test]
    fn the_filter_matches_key_or_summary_in_any_case() {
        let issues = [
            issue("CXMDEV-1720", "Hub login loops after SSO timeout"),
            issue("CXMDEV-1702", "Survey export uses server timezone"),
            issue("ELIS-9", "Translate invoice PDF footer"),
        ];
        let keys = |query: &str| -> Vec<&str> {
            filter_issues(&issues, query)
                .into_iter()
                .map(|issue| issue.key.as_str())
                .collect()
        };
        let all = ["CXMDEV-1720", "CXMDEV-1702", "ELIS-9"];
        assert_eq!(keys(""), all);
        assert_eq!(keys("  "), all);
        assert_eq!(keys("cxmdev-17"), ["CXMDEV-1720", "CXMDEV-1702"]);
        assert_eq!(keys("Elis"), ["ELIS-9"]);
        assert_eq!(keys("TIMEZONE"), ["CXMDEV-1702"]);
        assert_eq!(keys("sso tim"), ["CXMDEV-1720"]);
        assert_eq!(keys(" pdf "), ["ELIS-9"]);
        assert!(keys("no such issue").is_empty());
    }

    #[test]
    fn issue_titles_use_the_key_and_the_first_summary_line() {
        let key = JiraKey::parse("CXMDEV-1720").expect("key");
        assert_eq!(
            issue_title(&key, "Hub login loops after SSO timeout"),
            "CXMDEV-1720 Hub login loops after SSO timeout"
        );
        assert_eq!(
            issue_title(&key, "Hub login loops\nafter SSO timeout"),
            "CXMDEV-1720 Hub login loops"
        );
        assert_eq!(issue_title(&key, "  Hub\tlogin  "), "CXMDEV-1720 Hub login");
        assert_eq!(issue_title(&key, ""), "CXMDEV-1720");
        assert_eq!(issue_title(&key, "\nafter"), "CXMDEV-1720");
    }

    #[test]
    fn an_empty_rail_says_why() {
        assert_eq!(
            empty_rail_message(true, true, false),
            Some(NO_MATCHING_ISSUES)
        );
        assert_eq!(empty_rail_message(false, true, true), Some(NO_ISSUES));
        assert_eq!(empty_rail_message(false, false, true), Some(LOADING_ISSUES));
        assert_eq!(empty_rail_message(false, false, false), None);
    }
}
