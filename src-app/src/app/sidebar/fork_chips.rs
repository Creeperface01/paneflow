use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, deferred, div,
    point, prelude::FluentBuilder, px, svg,
};
use paneflow_fork::{JiraKey, LinkValue, PrUrl};

use super::lane::{
    STATUS_BADGE_HEIGHT, STATUS_BADGE_PADDING_X, STATUS_BADGE_RADIUS, STATUS_BADGE_TINT_DARK,
    STATUS_BADGE_TINT_LIGHT,
};
use super::{SIDEBAR_ROW_LINE_HEIGHT, sidebar_glyph_top};
use crate::PaneFlowApp;
use crate::app::pull_request::PrState;
use crate::ui_primitives::TooltipDelayExt;
use crate::ui_primitives::action_menu::{ActionMenu, MenuElement, MenuGlyph, MenuItem};
use crate::workspace::{Tab, Workspace};

pub(super) const CHIP_COMPACT_BELOW_ROW_WIDTH: f32 = 320.0;
const CHIP_GAP: f32 = 4.;
const CHIP_GLYPH_GAP: f32 = 4.;
const JIRA_GLYPH_SIDE: f32 = 8.;
const JIRA_GLYPH_DARK: u32 = 0x4c9aff;
const JIRA_GLYPH_LIGHT: u32 = 0x0052cc;
const PR_GLYPH_SIZE: f32 = 11.;
const PR_GLYPH: &str = "icons/git-pull-request.svg";
const MENU_TOP: f32 = 22.;
const MENU_PRIORITY: usize = 3;
const DISMISS_WIDTH: f32 = 16.;
const DISMISS_GLYPH_SIZE: f32 = 12.;
const DISMISS_TOOLTIP: &str = "Remove this link from the tab";
const PR_STATES_BY_RANK: [PrState; 4] = [
    PrState::Open,
    PrState::Draft,
    PrState::Merged,
    PrState::Closed,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChipKind {
    Jira,
    Pr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChipMenu {
    pub tab_id: u64,
    pub kind: ChipKind,
}

pub(super) struct JiraChipItem {
    pub key: JiraKey,
    pub summary: Option<SharedString>,
    pub status: Option<SharedString>,
}

pub(super) struct PrChipItem {
    pub url: PrUrl,
    pub title: Option<SharedString>,
    pub state: Option<PrState>,
}

pub(super) struct TabChips {
    pub conversations: Vec<String>,
    pub jira: Vec<JiraChipItem>,
    pub prs: Vec<PrChipItem>,
}

impl TabChips {
    fn count(&self, kind: ChipKind) -> usize {
        match kind {
            ChipKind::Jira => self.jira.len(),
            ChipKind::Pr => self.prs.len(),
        }
    }

    fn first_label(&self, kind: ChipKind) -> String {
        match kind {
            ChipKind::Jira => self.jira.first().map(|item| item.key.as_str().to_string()),
            ChipKind::Pr => self.prs.first().map(|item| item.url.number().to_string()),
        }
        .unwrap_or_default()
    }

    fn single_link(&self, kind: ChipKind) -> Option<LinkValue> {
        match kind {
            ChipKind::Jira => match self.jira.as_slice() {
                [one] => Some(LinkValue::Jira(one.key.clone())),
                _ => None,
            },
            ChipKind::Pr => match self.prs.as_slice() {
                [one] => Some(LinkValue::Pr(one.url.clone())),
                _ => None,
            },
        }
    }
}

fn chips_compact(content_width: f32) -> bool {
    content_width < CHIP_COMPACT_BELOW_ROW_WIDTH
}

pub(super) fn chip_label(kind: ChipKind, count: usize, first: &str, compact: bool) -> String {
    if compact {
        return count.to_string();
    }
    match (kind, count) {
        (_, 0) => String::new(),
        (ChipKind::Jira, 1) => first.to_string(),
        (ChipKind::Jira, count) => format!("{first} +{}", count - 1),
        (ChipKind::Pr, 1) => format!("#{first}"),
        (ChipKind::Pr, count) => format!("{count} PRs \u{25be}"),
    }
}

pub(super) fn pr_chip_state(items: &[PrChipItem]) -> Option<PrState> {
    items
        .iter()
        .filter_map(|item| item.state)
        .max_by_key(|state| state.rank())
}

fn pr_state_name(state: PrState) -> &'static str {
    match state {
        PrState::Open => "Open",
        PrState::Draft => "Draft",
        PrState::Merged => "Merged",
        PrState::Closed => "Closed",
    }
}

fn joined(head: &str, tail: Option<&str>) -> String {
    match tail {
        Some(tail) => format!("{head} \u{b7} {tail}"),
        None => head.to_string(),
    }
}

fn single_tooltip(described: Option<&str>, state: Option<&str>, value: &str) -> String {
    joined(described.unwrap_or(value), state)
}

fn pr_counts(items: &[PrChipItem]) -> String {
    let mut parts: Vec<String> = PR_STATES_BY_RANK
        .iter()
        .filter_map(|state| {
            let count = items
                .iter()
                .filter(|item| item.state == Some(*state))
                .count();
            (count > 0).then(|| format!("{count} {}", state.wire_str()))
        })
        .collect();
    if parts.is_empty() {
        return format!("{} pull requests", items.len());
    }
    let unknown = items.iter().filter(|item| item.state.is_none()).count();
    if unknown > 0 {
        parts.push(format!("{unknown} unknown"));
    }
    parts.join(" \u{b7} ")
}

pub(super) fn chip_tooltip(chips: &TabChips, kind: ChipKind) -> String {
    match kind {
        ChipKind::Jira => match chips.jira.as_slice() {
            [one] => single_tooltip(
                one.summary.as_deref(),
                one.status.as_deref(),
                one.key.as_str(),
            ),
            many => format!("{} Jira issues", many.len()),
        },
        ChipKind::Pr => match chips.prs.as_slice() {
            [one] => single_tooltip(
                one.title.as_deref(),
                one.state.map(pr_state_name),
                &one.url.url(),
            ),
            many => pr_counts(many),
        },
    }
}

pub(super) fn trailing(diffstat: Option<AnyElement>, chips: Vec<AnyElement>) -> Option<AnyElement> {
    if diffstat.is_none() && chips.is_empty() {
        return None;
    }
    Some(
        div()
            .flex_none()
            .ml_auto()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(CHIP_GAP))
            .children(chips)
            .children(diffstat)
            .into_any_element(),
    )
}

fn chip_selector(kind: ChipKind, tab_id: u64) -> String {
    match kind {
        ChipKind::Jira => format!("fork-chip-jira-{tab_id}"),
        ChipKind::Pr => format!("fork-chip-pr-{tab_id}"),
    }
}

fn is_light(ui: crate::theme::UiColors) -> bool {
    ui.base.l > 0.5
}

fn jira_glyph(ui: crate::theme::UiColors) -> AnyElement {
    let color = gpui::Hsla::from(gpui::rgb(if is_light(ui) {
        JIRA_GLYPH_LIGHT
    } else {
        JIRA_GLYPH_DARK
    }));
    div()
        .flex_none()
        .size(px(JIRA_GLYPH_SIDE * std::f32::consts::SQRT_2))
        .child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let center = bounds.center();
                    let half = bounds.size.width.min(bounds.size.height) / 2.;
                    let mut diamond = gpui::PathBuilder::fill();
                    diamond.move_to(point(center.x, center.y - half));
                    diamond.line_to(point(center.x + half, center.y));
                    diamond.line_to(point(center.x, center.y + half));
                    diamond.line_to(point(center.x - half, center.y));
                    diamond.close();
                    if let Ok(path) = diamond.build() {
                        window.paint_path(path, color);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn pr_glyph(state: Option<PrState>, ui: crate::theme::UiColors) -> AnyElement {
    svg()
        .size(px(PR_GLYPH_SIZE))
        .flex_none()
        .path(PR_GLYPH)
        .text_color(state.map_or(ui.muted, |state| state.color(ui)))
        .into_any_element()
}

fn chip_pill(
    kind: ChipKind,
    tab_id: u64,
    glyph: AnyElement,
    label: String,
    ui: crate::theme::UiColors,
) -> Stateful<gpui::Div> {
    let selector = chip_selector(kind, tab_id);
    let tint = if is_light(ui) {
        STATUS_BADGE_TINT_LIGHT
    } else {
        STATUS_BADGE_TINT_DARK
    };
    crate::ui_primitives::squircle_skin(
        div()
            .id(SharedString::from(selector.clone()))
            .flex_none()
            .mt(px(sidebar_glyph_top(STATUS_BADGE_HEIGHT)))
            .h(px(STATUS_BADGE_HEIGHT))
            .px(px(STATUS_BADGE_PADDING_X))
            .flex()
            .items_center()
            .gap(px(CHIP_GLYPH_GAP))
            .text_size(crate::ui_primitives::BODY)
            .line_height(px(STATUS_BADGE_HEIGHT))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .text_color(ui.text)
            .debug_selector({
                let selector = selector.clone();
                move || selector
            }),
        SharedString::from(format!("{selector}-group")),
        STATUS_BADGE_RADIUS,
        Some(ui.text.opacity(tint)),
        None,
    )
    .child(glyph)
    .child(label)
}

fn chip_slot(pill: Stateful<gpui::Div>, menu: Option<AnyElement>) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .h(px(SIDEBAR_ROW_LINE_HEIGHT))
        .flex()
        .flex_row()
        .items_start()
        .child(pill)
        .children(menu)
        .into_any_element()
}

fn jira_item_text(item: &JiraChipItem) -> (String, Option<String>) {
    let key = item.key.as_str();
    let label = match &item.summary {
        Some(summary) => format!("{key} {summary}"),
        None => key.to_string(),
    };
    (label, item.status.as_ref().map(|status| status.to_string()))
}

fn pr_item_text(item: &PrChipItem) -> (String, String) {
    let number = item.url.number();
    let label = match &item.title {
        Some(title) => format!("#{number} {title}"),
        None => format!("#{number}"),
    };
    (
        label,
        joined(item.url.repo(), item.state.map(pr_state_name)),
    )
}

fn jira_menu_item(item: &JiraChipItem, ui: crate::theme::UiColors) -> MenuItem<LinkValue> {
    let (label, detail) = jira_item_text(item);
    let glyph: MenuElement = Rc::new(move || jira_glyph(ui));
    let entry = MenuItem::new(label, LinkValue::Jira(item.key.clone()))
        .glyph(Some(MenuGlyph::Element(glyph)));
    match detail {
        Some(detail) => entry.detail(detail),
        None => entry,
    }
}

fn pr_menu_item(item: &PrChipItem, ui: crate::theme::UiColors) -> MenuItem<LinkValue> {
    let (label, detail) = pr_item_text(item);
    let state = item.state;
    let glyph: MenuElement = Rc::new(move || pr_glyph(state, ui));
    MenuItem::new(label, LinkValue::Pr(item.url.clone()))
        .glyph(Some(MenuGlyph::Element(glyph)))
        .detail(detail)
}

type DismissLink = Rc<dyn Fn(&mut App)>;

fn dismiss_button(
    id: SharedString,
    dismiss: DismissLink,
    ui: crate::theme::UiColors,
) -> AnyElement {
    let group = SharedString::from(format!("{id}-hover"));
    div()
        .id(id)
        .group(group.clone())
        .flex_none()
        .size(px(DISMISS_WIDTH))
        .flex()
        .items_center()
        .justify_center()
        .role(Role::Button)
        .aria_label(DISMISS_TOOLTIP)
        .delayed_tooltip(crate::ui_primitives::text_tooltip(DISMISS_TOOLTIP))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_: &ClickEvent, _, cx| {
            cx.stop_propagation();
            dismiss(cx);
        })
        .child(
            svg()
                .size(px(DISMISS_GLYPH_SIZE))
                .flex_none()
                .path("icons/close.svg")
                .text_color(ui.muted)
                .group_hover(group, move |style| style.text_color(ui.text)),
        )
        .into_any_element()
}

impl PaneFlowApp {
    pub(super) fn fork_chip_items(&self, ws: &Workspace, tab: &Tab, cx: &App) -> TabChips {
        let links = self.fork_tab_links(ws, tab, cx);
        TabChips {
            conversations: links.conversations,
            jira: links
                .jira
                .into_iter()
                .map(|key| JiraChipItem {
                    key,
                    summary: None,
                    status: None,
                })
                .collect(),
            prs: links
                .prs
                .into_iter()
                .map(|url| PrChipItem {
                    url,
                    title: None,
                    state: None,
                })
                .collect(),
        }
    }

    pub(super) fn fork_render_tab_chips(
        &self,
        ws: &Workspace,
        tab: &Tab,
        content_width: f32,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let chips = self.fork_chip_items(ws, tab, cx);
        let compact = chips_compact(content_width);
        [ChipKind::Jira, ChipKind::Pr]
            .into_iter()
            .filter(|kind| chips.count(*kind) > 0)
            .map(|kind| self.fork_render_chip(&chips, kind, tab.id, compact, ui, cx))
            .collect()
    }

    fn fork_render_chip(
        &self,
        chips: &TabChips,
        kind: ChipKind,
        tab_id: u64,
        compact: bool,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu = ChipMenu { tab_id, kind };
        let open = self.fork_links.chip_menu == Some(menu);
        let glyph = match kind {
            ChipKind::Jira => jira_glyph(ui),
            ChipKind::Pr => pr_glyph(pr_chip_state(&chips.prs), ui),
        };
        let label = chip_label(kind, chips.count(kind), &chips.first_label(kind), compact);
        let tooltip = SharedString::from(chip_tooltip(chips, kind));
        let single = chips.single_link(kind);
        let toggles = single.is_none();
        let pill = chip_pill(kind, tab_id, glyph, label, ui)
            .role(Role::Button)
            .aria_label(tooltip.clone())
            .when(toggles, |pill| pill.aria_expanded(open))
            .delayed_tooltip(crate::ui_primitives::text_tooltip(tooltip))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if toggles {
                        this.fork_links.chip_menu = (!open).then_some(menu);
                        cx.notify();
                    }
                }),
            )
            .when_some(single, |pill, value| {
                pill.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.fork_open_link(&value, cx);
                }))
            });
        let dropdown = open.then(|| self.fork_render_chip_menu(chips, kind, tab_id, ui, cx));
        chip_slot(pill, dropdown)
    }

    fn fork_render_chip_menu(
        &self,
        chips: &TabChips,
        kind: ChipKind,
        tab_id: u64,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = cx.weak_entity();
        let conversations: Rc<[String]> = Rc::from(chips.conversations.clone());
        let closes = chips.count(kind) <= 1;
        let entries: Vec<(LinkValue, MenuItem<LinkValue>)> = match kind {
            ChipKind::Jira => chips
                .jira
                .iter()
                .map(|item| (LinkValue::Jira(item.key.clone()), jira_menu_item(item, ui)))
                .collect(),
            ChipKind::Pr => chips
                .prs
                .iter()
                .map(|item| (LinkValue::Pr(item.url.clone()), pr_menu_item(item, ui)))
                .collect(),
        };
        let items = entries
            .into_iter()
            .enumerate()
            .map(|(index, (value, item))| {
                let app = app.clone();
                let conversations = conversations.clone();
                let dismiss: DismissLink = Rc::new(move |cx| {
                    let _ = app.update(cx, |this, cx| {
                        this.fork_dismiss_link(&conversations, &value, cx);
                        if closes {
                            this.fork_links.chip_menu = None;
                            cx.notify();
                        }
                    });
                });
                let id = SharedString::from(format!("fork-chip-dismiss-{tab_id}-{index}"));
                let button: MenuElement =
                    Rc::new(move || dismiss_button(id.clone(), dismiss.clone(), ui));
                item.trailing(px(DISMISS_WIDTH), button)
            });
        let handlers = self.menu_handlers(
            cx,
            |this, value: &LinkValue, _, cx| {
                this.fork_links.chip_menu = None;
                this.fork_open_link(value, cx);
            },
            |this| this.fork_links.chip_menu = None,
        );
        deferred(crate::ui_primitives::menu_reveal(
            SharedString::from(format!("fork-chip-menu-reveal-{tab_id}")),
            div()
                .absolute()
                .top(px(MENU_TOP))
                .right(px(0.))
                .occlude()
                .child(ActionMenu::new().items(items).element(
                    SharedString::from(format!("fork-chip-menu-{tab_id}")),
                    handlers,
                    ui,
                )),
        ))
        .with_priority(MENU_PRIORITY)
        .into_any_element()
    }

    fn fork_open_link(&mut self, value: &LinkValue, cx: &mut Context<Self>) {
        match value {
            LinkValue::Pr(url) => self.open_external_url(url.url(), cx),
            LinkValue::Jira(key) => match self.fork_jira_browse_url(key) {
                Some(url) => self.open_external_url(url, cx),
                None => self.show_toast(
                    format!(
                        "Set your Jira site in Settings > Jira to open {}.",
                        key.as_str()
                    ),
                    cx,
                ),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        SIDEBAR_BRANCH_GAP, SIDEBAR_TITLE_ROW_GAP, sidebar_title_row, sidebar_title_with_trailing,
    };
    use super::*;

    fn jira(raw: &str, summary: Option<&str>, status: Option<&str>) -> JiraChipItem {
        JiraChipItem {
            key: JiraKey::parse(raw).expect("key"),
            summary: summary.map(|text| SharedString::from(text.to_string())),
            status: status.map(|text| SharedString::from(text.to_string())),
        }
    }

    fn pr(number: u64, title: Option<&str>, state: Option<PrState>) -> PrChipItem {
        PrChipItem {
            url: PrUrl::parse(&format!("https://github.com/o/r/pull/{number}")).expect("pr"),
            title: title.map(|text| SharedString::from(text.to_string())),
            state,
        }
    }

    fn chips(jira: Vec<JiraChipItem>, prs: Vec<PrChipItem>) -> TabChips {
        TabChips {
            conversations: vec!["a".to_string()],
            jira,
            prs,
        }
    }

    #[test]
    fn chip_labels_follow_the_count_and_width() {
        assert_eq!(
            chip_label(ChipKind::Jira, 1, "CXMDEV-1683", false),
            "CXMDEV-1683"
        );
        assert_eq!(
            chip_label(ChipKind::Jira, 2, "CXMDEV-1702", false),
            "CXMDEV-1702 +1"
        );
        assert_eq!(
            chip_label(ChipKind::Jira, 3, "CXMDEV-1702", false),
            "CXMDEV-1702 +2"
        );
        assert_eq!(chip_label(ChipKind::Pr, 1, "482", false), "#482");
        assert_eq!(chip_label(ChipKind::Pr, 2, "491", false), "2 PRs \u{25be}");
        assert_eq!(chip_label(ChipKind::Jira, 1, "CXMDEV-1683", true), "1");
        assert_eq!(chip_label(ChipKind::Jira, 2, "CXMDEV-1702", true), "2");
        assert_eq!(chip_label(ChipKind::Pr, 1, "482", true), "1");
        assert_eq!(chip_label(ChipKind::Pr, 3, "491", true), "3");
        assert!(chips_compact(CHIP_COMPACT_BELOW_ROW_WIDTH - 1.));
        assert!(!chips_compact(CHIP_COMPACT_BELOW_ROW_WIDTH));
        assert!(!chips_compact(402.));
    }

    #[test]
    fn the_pr_chip_takes_the_most_important_state() {
        let open = || pr(1, None, Some(PrState::Open));
        let draft = || pr(2, None, Some(PrState::Draft));
        let merged = || pr(3, None, Some(PrState::Merged));
        let closed = || pr(4, None, Some(PrState::Closed));
        assert_eq!(
            pr_chip_state(&[closed(), merged(), draft(), open()]),
            Some(PrState::Open)
        );
        assert_eq!(
            pr_chip_state(&[closed(), merged(), draft()]),
            Some(PrState::Draft)
        );
        assert_eq!(pr_chip_state(&[closed(), merged()]), Some(PrState::Merged));
        assert_eq!(
            pr_chip_state(&[pr(5, None, None), closed()]),
            Some(PrState::Closed)
        );
        assert_eq!(pr_chip_state(&[pr(5, None, None)]), None);
        assert_eq!(pr_chip_state(&[]), None);
    }

    #[test]
    fn tooltips_count_by_state() {
        let bare = chips(vec![jira("CXM-1", None, None)], vec![pr(5, None, None)]);
        assert_eq!(chip_tooltip(&bare, ChipKind::Jira), "CXM-1");
        assert_eq!(
            chip_tooltip(&bare, ChipKind::Pr),
            "https://github.com/o/r/pull/5"
        );

        let described = chips(
            vec![jira("CXM-1", Some("Fix the export"), Some("In Progress"))],
            vec![pr(5, Some("Fix timezone"), Some(PrState::Merged))],
        );
        assert_eq!(
            chip_tooltip(&described, ChipKind::Jira),
            "Fix the export \u{b7} In Progress"
        );
        assert_eq!(
            chip_tooltip(&described, ChipKind::Pr),
            "Fix timezone \u{b7} Merged"
        );

        let several = chips(
            vec![jira("CXM-1", None, None), jira("CXM-2", None, None)],
            vec![
                pr(1, None, Some(PrState::Merged)),
                pr(2, None, Some(PrState::Open)),
                pr(3, None, Some(PrState::Open)),
            ],
        );
        assert_eq!(chip_tooltip(&several, ChipKind::Jira), "2 Jira issues");
        assert_eq!(
            chip_tooltip(&several, ChipKind::Pr),
            "2 open \u{b7} 1 merged"
        );

        let partly_known = chips(
            Vec::new(),
            vec![pr(1, None, Some(PrState::Closed)), pr(2, None, None)],
        );
        assert_eq!(
            chip_tooltip(&partly_known, ChipKind::Pr),
            "1 closed \u{b7} 1 unknown"
        );
        let unknown = chips(Vec::new(), vec![pr(1, None, None), pr(2, None, None)]);
        assert_eq!(chip_tooltip(&unknown, ChipKind::Pr), "2 pull requests");
    }

    #[test]
    fn menu_items_name_each_link_with_its_details() {
        assert_eq!(
            jira_item_text(&jira("CXM-1", None, None)),
            ("CXM-1".to_string(), None)
        );
        assert_eq!(
            jira_item_text(&jira("CXM-1", Some("Fix the export"), Some("In Progress"))),
            (
                "CXM-1 Fix the export".to_string(),
                Some("In Progress".to_string())
            )
        );
        assert_eq!(
            pr_item_text(&pr(491, None, None)),
            ("#491".to_string(), "r".to_string())
        );
        assert_eq!(
            pr_item_text(&pr(491, Some("Fix timezone"), Some(PrState::Open))),
            ("#491 Fix timezone".to_string(), "r \u{b7} Open".to_string())
        );
    }

    fn title_and_chip_widths(
        cx: &mut gpui::VisualTestContext,
        row_width: f32,
        title_width: f32,
    ) -> (f32, f32, f32) {
        use gpui::{AvailableSpace, size};

        let ui = crate::theme::ui_colors();
        cx.draw(
            point(px(0.), px(0.)),
            size(
                AvailableSpace::Definite(px(row_width)),
                AvailableSpace::Definite(px(SIDEBAR_ROW_LINE_HEIGHT)),
            ),
            |_, _| {
                let chips = vec![
                    chip_slot(
                        chip_pill(
                            ChipKind::Jira,
                            7,
                            jira_glyph(ui),
                            chip_label(ChipKind::Jira, 2, "CXMDEV-1702", false),
                            ui,
                        ),
                        None,
                    ),
                    chip_slot(
                        chip_pill(
                            ChipKind::Pr,
                            7,
                            pr_glyph(Some(PrState::Open), ui),
                            chip_label(ChipKind::Pr, 2, "491", false),
                            ui,
                        ),
                        None,
                    ),
                ];
                let title = div()
                    .flex_initial()
                    .min_w_0()
                    .debug_selector(|| "title".into())
                    .child(div().flex_none().w(px(title_width)).h(px(10.)));
                sidebar_title_row(
                    row_width,
                    div()
                        .child(sidebar_title_with_trailing(
                            title,
                            None::<gpui::Div>,
                            SIDEBAR_BRANCH_GAP,
                        ))
                        .children(trailing(None, chips)),
                    div(),
                )
            },
        );
        let mut width = |selector: &'static str| {
            cx.debug_bounds(selector)
                .map(|bounds| bounds.size.width.as_f32())
                .unwrap_or_default()
        };
        (
            width("title"),
            width("fork-chip-jira-7"),
            width("fork-chip-pr-7"),
        )
    }

    #[gpui::test]
    fn a_long_title_truncates_before_the_chips_do(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let (_, jira_natural, pr_natural) = title_and_chip_widths(cx, 2000., 20.);
        assert!(jira_natural > 0. && pr_natural > 0., "both chips are drawn");

        let (title, jira, pr) = title_and_chip_widths(cx, 240., 400.);
        assert_eq!((jira, pr), (jira_natural, pr_natural));
        assert_eq!(
            title,
            240. - SIDEBAR_TITLE_ROW_GAP - (jira + 4. + pr),
            "the title gives up the room the chips need"
        );
    }
}
