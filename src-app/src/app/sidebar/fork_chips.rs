use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, ContentMask, Context, Element, ElementId,
    FontWeight, GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, LayoutId,
    Length, MouseButton, ParentElement, Pixels, Role, SharedString, Size, Stateful,
    StatefulInteractiveElement, Style, Styled, Window, deferred, div, point,
    prelude::FluentBuilder, px, size, svg,
};
use paneflow_fork::{JiraKey, LinkValue, PrUrl};

use super::lane::{
    STATUS_BADGE_HEIGHT, STATUS_BADGE_PADDING_X, STATUS_BADGE_RADIUS, STATUS_BADGE_TINT_DARK,
    STATUS_BADGE_TINT_LIGHT,
};
use super::{SIDEBAR_ROW_LINE_HEIGHT, SIDEBAR_TITLE_ROW_GAP, sidebar_glyph_top};
use crate::PaneFlowApp;
use crate::app::pull_request::PrState;
use crate::ui_primitives::TooltipDelayExt;
use crate::ui_primitives::action_menu::{ActionMenu, MenuElement, MenuGlyph, MenuItem};
use crate::workspace::{Tab, Workspace};

const CHIP_MIN_TITLE_WIDTH: f32 = 48.0;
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AnchorState {
    #[default]
    Opening,
    Shown,
    Lost,
}

#[derive(Clone, Debug, Default)]
struct MenuAnchor(Rc<Cell<AnchorState>>);

impl MenuAnchor {
    fn live(&self) -> bool {
        self.0.get() != AnchorState::Lost
    }

    fn is(&self, other: &MenuAnchor) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn keeps(&self, drawn_last_frame: bool) -> bool {
        let kept = match self.0.get() {
            AnchorState::Opening => true,
            AnchorState::Shown => drawn_last_frame,
            AnchorState::Lost => false,
        };
        self.0.set(if kept {
            AnchorState::Shown
        } else {
            AnchorState::Lost
        });
        kept
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ChipMenu {
    tab_id: u64,
    kind: ChipKind,
    anchor: MenuAnchor,
}

impl ChipMenu {
    fn new(tab_id: u64, kind: ChipKind) -> Self {
        Self {
            tab_id,
            kind,
            anchor: MenuAnchor::default(),
        }
    }

    fn lost(&self, tab_id: u64, kind: ChipKind) -> bool {
        self.tab_id == tab_id && self.kind == kind && !self.anchor.live()
    }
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

fn chips_compact(available: f32, head: f32, title: f32, full_cluster: f32) -> bool {
    let fixed = (head - title).max(0.);
    let title_floor = title.min(CHIP_MIN_TITLE_WIDTH);
    available < fixed + title_floor + SIDEBAR_TITLE_ROW_GAP + full_cluster
}

fn place_line(available: f32, head: f32, title: f32, cluster: f32) -> (f32, f32) {
    let fixed = (head - title).max(0.);
    let head_width = head.min((available - SIDEBAR_TITLE_ROW_GAP - cluster).max(fixed));
    let cluster_left = (head_width + SIDEBAR_TITLE_ROW_GAP).max(available - cluster);
    (head_width, cluster_left)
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

type TitleProbe = Rc<Cell<Option<LayoutId>>>;

struct LayoutProbe {
    child: AnyElement,
    layout: TitleProbe,
}

impl Element for LayoutProbe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = self.child.request_layout(window, cx);
        self.layout.set(Some(layout));
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

struct ChipPair {
    full: AnyElement,
    compact: AnyElement,
}

struct ChipLineMenu {
    chip: usize,
    anchor: MenuAnchor,
    element: AnyElement,
}

pub(super) struct TabChipLine {
    tab_id: u64,
    title: TitleProbe,
    chips: Vec<ChipPair>,
    menu: Option<ChipLineMenu>,
}

impl TabChipLine {
    pub(super) fn title(&self, title: impl IntoElement) -> AnyElement {
        LayoutProbe {
            child: title.into_any_element(),
            layout: self.title.clone(),
        }
        .into_any_element()
    }

    pub(super) fn line(self, head: gpui::Div, diffstat: Option<AnyElement>) -> gpui::Div {
        if self.chips.is_empty() {
            return head.children(diffstat.map(|chip| div().flex_none().ml_auto().child(chip)));
        }
        div().child(ChipLine {
            id: ElementId::from(SharedString::from(format!(
                "fork-chip-line-{}",
                self.tab_id
            ))),
            head: head
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SIDEBAR_TITLE_ROW_GAP))
                .max_w_full()
                .into_any_element(),
            title: self.title,
            chips: self.chips,
            diffstat,
            menu: self.menu,
        })
    }
}

struct ChipLine {
    id: ElementId,
    head: AnyElement,
    title: TitleProbe,
    chips: Vec<ChipPair>,
    diffstat: Option<AnyElement>,
    menu: Option<ChipLineMenu>,
}

struct ChipLineSizes {
    head: Size<Pixels>,
    title: Pixels,
    full: Vec<Size<Pixels>>,
    compact: Vec<Size<Pixels>>,
    diffstat: Option<Size<Pixels>>,
}

fn natural_space() -> Size<AvailableSpace> {
    size(AvailableSpace::MaxContent, AvailableSpace::MinContent)
}

fn cluster_width(chips: &[Size<Pixels>], diffstat: Option<Size<Pixels>>) -> f32 {
    chips
        .iter()
        .map(|chip| chip.width.as_f32())
        .chain(diffstat.map(|diffstat| diffstat.width.as_f32()))
        .enumerate()
        .map(|(index, width)| if index == 0 { width } else { CHIP_GAP + width })
        .sum()
}

impl Element for ChipLine {
    type RequestLayoutState = ChipLineSizes;
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ChipLineSizes) {
        let head = self.head.layout_as_root(natural_space(), window, cx);
        let title = self
            .title
            .get()
            .map_or(px(0.), |layout| window.layout_bounds(layout).size.width);
        let full: Vec<_> = self
            .chips
            .iter_mut()
            .map(|chip| chip.full.layout_as_root(natural_space(), window, cx))
            .collect();
        let compact: Vec<_> = self
            .chips
            .iter_mut()
            .map(|chip| chip.compact.layout_as_root(natural_space(), window, cx))
            .collect();
        let diffstat = self
            .diffstat
            .as_mut()
            .map(|diffstat| diffstat.layout_as_root(natural_space(), window, cx));
        let menu = &self.menu;
        let keeps_menu = match global_id {
            Some(id) => window.with_element_state::<bool, _>(id, |drawn, _| {
                let kept = menu
                    .as_ref()
                    .is_some_and(|menu| menu.anchor.keeps(drawn.unwrap_or(false)));
                (kept, kept)
            }),
            None => menu.is_some(),
        };
        if !keeps_menu {
            self.menu = None;
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.element.layout_as_root(natural_space(), window, cx);
        }
        let natural_width =
            head.width + px(SIDEBAR_TITLE_ROW_GAP) + px(cluster_width(&full, diffstat));
        let natural_height = full
            .iter()
            .chain(compact.iter())
            .chain(diffstat.iter())
            .fold(head.height, |tallest, slot| tallest.max(slot.height));
        let style = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            min_size: size(px(0.).into(), Length::Auto),
            ..Default::default()
        };
        let layout_id = window.request_measured_layout(style, move |known, _, _, _| {
            size(
                known.width.unwrap_or(natural_width),
                known.height.unwrap_or(natural_height),
            )
        });
        (
            layout_id,
            ChipLineSizes {
                head,
                title,
                full,
                compact,
                diffstat,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        sizes: &mut ChipLineSizes,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let available = bounds.size.width.as_f32();
        let head = sizes.head.width.as_f32();
        let title = sizes.title.as_f32();
        let compact = chips_compact(
            available,
            head,
            title,
            cluster_width(&sizes.full, sizes.diffstat),
        );
        let chip_sizes = if compact { &sizes.compact } else { &sizes.full };
        let (head_width, cluster_left) = place_line(
            available,
            head,
            title,
            cluster_width(chip_sizes, sizes.diffstat),
        );
        let middle = |height: Pixels| bounds.origin.y + (bounds.size.height - height) / 2.;
        let menu_chip = self.menu.as_ref().map(|menu| menu.chip);
        let mut menu_origin = None;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let head_size = if px(head_width) < sizes.head.width {
                self.head.layout_as_root(
                    size(
                        AvailableSpace::Definite(px(head_width)),
                        AvailableSpace::MinContent,
                    ),
                    window,
                    cx,
                )
            } else {
                sizes.head
            };
            self.head
                .prepaint_at(point(bounds.origin.x, middle(head_size.height)), window, cx);
            let mut left = bounds.origin.x + px(cluster_left);
            for (index, (chip, natural)) in self.chips.iter_mut().zip(chip_sizes).enumerate() {
                let top = middle(natural.height);
                let element = if compact {
                    &mut chip.compact
                } else {
                    &mut chip.full
                };
                element.prepaint_at(point(left, top), window, cx);
                left += natural.width;
                if menu_chip == Some(index) {
                    menu_origin = Some(point(left, top));
                }
                left += px(CHIP_GAP);
            }
            if let (Some(diffstat), Some(natural)) = (self.diffstat.as_mut(), sizes.diffstat) {
                diffstat.prepaint_at(point(left, middle(natural.height)), window, cx);
            }
        });
        match (self.menu.as_mut(), menu_origin) {
            (Some(menu), Some(origin)) => {
                menu.element.prepaint_at(origin, window, cx);
            }
            _ => self.menu = None,
        }
        compact
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut ChipLineSizes,
        compact: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.head.paint(window, cx);
            for chip in &mut self.chips {
                if *compact {
                    chip.compact.paint(window, cx);
                } else {
                    chip.full.paint(window, cx);
                }
            }
            if let Some(diffstat) = self.diffstat.as_mut() {
                diffstat.paint(window, cx);
            }
        });
        if let Some(menu) = self.menu.as_mut() {
            menu.element.paint(window, cx);
        }
    }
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
    compact: bool,
    glyph: AnyElement,
    label: String,
    ui: crate::theme::UiColors,
) -> Stateful<gpui::Div> {
    let selector = chip_selector(kind, tab_id);
    let id = if compact {
        format!("{selector}-compact")
    } else {
        selector.clone()
    };
    let tint = if is_light(ui) {
        STATUS_BADGE_TINT_LIGHT
    } else {
        STATUS_BADGE_TINT_DARK
    };
    crate::ui_primitives::squircle_skin(
        div()
            .id(SharedString::from(id))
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

fn chip_slot(pill: Stateful<gpui::Div>) -> AnyElement {
    div()
        .flex_none()
        .h(px(SIDEBAR_ROW_LINE_HEIGHT))
        .flex()
        .flex_row()
        .items_start()
        .child(pill)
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
                .map(|key| {
                    let detail = self.fork_jira_detail(&key);
                    JiraChipItem {
                        summary: detail.map(|issue| SharedString::from(issue.summary.clone())),
                        status: detail.map(|issue| SharedString::from(issue.status.clone())),
                        key,
                    }
                })
                .collect(),
            prs: links
                .prs
                .into_iter()
                .map(|url| {
                    let info = self.fork_pr_info(&url);
                    PrChipItem {
                        title: info.map(|info| SharedString::from(info.title.clone())),
                        state: info.map(|info| info.state),
                        url,
                    }
                })
                .collect(),
        }
    }

    pub(super) fn fork_tab_chip_line(
        &self,
        ws: &Workspace,
        tab: &Tab,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> TabChipLine {
        let chips = self.fork_chip_items(ws, tab, cx);
        let shown = self.fork_shown_chip_menu(&chips, tab.id, cx);
        let kinds: Vec<ChipKind> = [ChipKind::Jira, ChipKind::Pr]
            .into_iter()
            .filter(|kind| chips.count(*kind) > 0)
            .collect();
        let pairs = kinds
            .iter()
            .map(|kind| {
                let open = shown.as_ref().is_some_and(|(shown, _)| shown == kind);
                ChipPair {
                    full: self.fork_render_chip(&chips, *kind, tab.id, false, open, ui, cx),
                    compact: self.fork_render_chip(&chips, *kind, tab.id, true, open, ui, cx),
                }
            })
            .collect();
        let menu = shown.and_then(|(kind, anchor)| {
            let chip = kinds.iter().position(|candidate| *candidate == kind)?;
            Some(ChipLineMenu {
                chip,
                anchor,
                element: self.fork_render_chip_menu(&chips, kind, tab.id, ui, cx),
            })
        });
        TabChipLine {
            tab_id: tab.id,
            title: TitleProbe::default(),
            chips: pairs,
            menu,
        }
    }

    fn fork_shown_chip_menu(
        &self,
        chips: &TabChips,
        tab_id: u64,
        cx: &mut Context<Self>,
    ) -> Option<(ChipKind, MenuAnchor)> {
        let menu = self
            .fork_links
            .chip_menu
            .as_ref()
            .filter(|menu| menu.tab_id == tab_id)?;
        if chips.count(menu.kind) > 1 && menu.anchor.live() {
            return Some((menu.kind, menu.anchor.clone()));
        }
        let stale = menu.anchor.clone();
        let app = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = app.update(cx, |this, cx| {
                if this
                    .fork_links
                    .chip_menu
                    .as_ref()
                    .is_some_and(|menu| menu.anchor.is(&stale))
                {
                    this.fork_links.chip_menu = None;
                    cx.notify();
                }
            });
        });
        None
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one chip of one tab, in one of its two widths"
    )]
    fn fork_render_chip(
        &self,
        chips: &TabChips,
        kind: ChipKind,
        tab_id: u64,
        compact: bool,
        open: bool,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glyph = match kind {
            ChipKind::Jira => jira_glyph(ui),
            ChipKind::Pr => pr_glyph(pr_chip_state(&chips.prs), ui),
        };
        let label = chip_label(kind, chips.count(kind), &chips.first_label(kind), compact);
        let tooltip = SharedString::from(chip_tooltip(chips, kind));
        let single = chips.single_link(kind);
        let toggles = single.is_none();
        let pill = chip_pill(kind, tab_id, compact, glyph, label, ui)
            .role(Role::Button)
            .aria_label(tooltip.clone())
            .when(toggles, |pill| pill.aria_expanded(open))
            .delayed_tooltip(crate::ui_primitives::text_tooltip(tooltip))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if toggles {
                        let lost = this
                            .fork_links
                            .chip_menu
                            .as_ref()
                            .is_some_and(|menu| menu.lost(tab_id, kind));
                        this.fork_links.chip_menu =
                            (!open || lost).then(|| ChipMenu::new(tab_id, kind));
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
        chip_slot(pill)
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
        let closes = chips.count(kind) <= 2;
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
        div()
            .relative()
            .flex_none()
            .w(px(0.))
            .h(px(SIDEBAR_ROW_LINE_HEIGHT))
            .child(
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
                .with_priority(MENU_PRIORITY),
            )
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
    use super::super::lane::{Lane, render_lane_slot};
    use super::super::meta::{SidebarAgentState, SidebarAgentSummary};
    use super::super::{
        SIDEBAR_BRANCH_GAP, SIDEBAR_FOLDER_SLOT_WIDTH, render_diffstat_counts,
        sidebar_hover_revealed_glyph_button, sidebar_row_trailing, sidebar_title_row,
        sidebar_title_with_trailing, sidebar_workspace_row_content_width,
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
    }

    #[test]
    fn chips_go_compact_once_full_labels_leave_less_than_a_minimum_title() {
        let fixed = SIDEBAR_FOLDER_SLOT_WIDTH + SIDEBAR_TITLE_ROW_GAP;
        let long_title = 300.;
        let cluster = 210.;
        let fits = fixed + CHIP_MIN_TITLE_WIDTH + SIDEBAR_TITLE_ROW_GAP + cluster;
        assert!(!chips_compact(
            fits,
            fixed + long_title,
            long_title,
            cluster
        ));
        assert!(chips_compact(
            fits - 1.,
            fixed + long_title,
            long_title,
            cluster
        ));

        let short_title = 20.;
        let fits_short = fixed + short_title + SIDEBAR_TITLE_ROW_GAP + cluster;
        assert!(!chips_compact(
            fits_short,
            fixed + short_title,
            short_title,
            cluster
        ));
        assert!(chips_compact(
            fits_short - 1.,
            fixed + short_title,
            short_title,
            cluster
        ));
    }

    #[test]
    fn the_line_keeps_the_fixed_head_and_pushes_the_chips_right() {
        let gap = SIDEBAR_TITLE_ROW_GAP;
        assert_eq!(place_line(400., 100., 60., 120.), (100., 280.));
        assert_eq!(place_line(200., 100., 60., 120.), (72., 80.));
        assert_eq!(place_line(100., 100., 60., 120.), (40., 40. + gap));
    }

    #[test]
    fn a_menu_stays_open_only_while_it_is_drawn_frame_after_frame() {
        let anchor = MenuAnchor::default();
        assert!(anchor.live());
        assert!(
            anchor.keeps(false),
            "the first frame after a click draws it"
        );
        assert!(anchor.keeps(true));
        assert!(anchor.keeps(true));
        assert!(!anchor.keeps(false), "a frame without it loses it");
        assert!(!anchor.live());
        assert!(
            !anchor.keeps(true),
            "a lost menu never comes back by itself"
        );
        assert!(anchor.is(&anchor.clone()));
        assert!(!anchor.is(&MenuAnchor::default()));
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

    fn chip_pair(kind: ChipKind, ui: crate::theme::UiColors) -> ChipPair {
        let glyph = || match kind {
            ChipKind::Jira => jira_glyph(ui),
            ChipKind::Pr => pr_glyph(Some(PrState::Open), ui),
        };
        let first = match kind {
            ChipKind::Jira => "CXMDEV-1702",
            ChipKind::Pr => "491",
        };
        let pill = |compact| {
            chip_slot(chip_pill(
                kind,
                7,
                compact,
                glyph(),
                chip_label(kind, 2, first, compact),
                ui,
            ))
        };
        ChipPair {
            full: pill(false),
            compact: pill(true),
        }
    }

    fn chip_line(menu: Option<ChipLineMenu>) -> TabChipLine {
        let ui = crate::theme::ui_colors();
        TabChipLine {
            tab_id: 7,
            title: TitleProbe::default(),
            chips: vec![chip_pair(ChipKind::Jira, ui), chip_pair(ChipKind::Pr, ui)],
            menu,
        }
    }

    fn long_title(line: &TabChipLine, width: f32) -> AnyElement {
        line.title(sidebar_title_with_trailing(
            div()
                .flex_initial()
                .min_w_0()
                .debug_selector(|| "title".into())
                .child(div().flex_none().w(px(width)).h(px(10.))),
            None::<gpui::Div>,
            SIDEBAR_BRANCH_GAP,
        ))
    }

    fn bounds_of(cx: &mut gpui::VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        cx.debug_bounds(selector).unwrap_or_default()
    }

    fn title_and_chip_widths(
        cx: &mut gpui::VisualTestContext,
        row_width: f32,
        title_width: f32,
    ) -> (f32, f32, f32) {
        cx.draw(
            point(px(0.), px(0.)),
            size(
                AvailableSpace::Definite(px(row_width)),
                AvailableSpace::Definite(px(SIDEBAR_ROW_LINE_HEIGHT)),
            ),
            |_, _| {
                let line = chip_line(None);
                let head = div().child(long_title(&line, title_width));
                sidebar_title_row(row_width, line.line(head, None), div())
            },
        );
        let mut width = |selector| bounds_of(cx, selector).size.width.as_f32();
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
        let full_chips = jira_natural + CHIP_GAP + pr_natural;

        let roomy = full_chips + SIDEBAR_TITLE_ROW_GAP + CHIP_MIN_TITLE_WIDTH + 30.;
        let (title, jira, pr) = title_and_chip_widths(cx, roomy, 400.);
        assert_eq!((jira, pr), (jira_natural, pr_natural));
        assert_eq!(
            title,
            roomy - SIDEBAR_TITLE_ROW_GAP - full_chips,
            "the title gives up the room the chips need"
        );

        let tight = full_chips + SIDEBAR_TITLE_ROW_GAP + CHIP_MIN_TITLE_WIDTH - 1.;
        let (title, jira, pr) = title_and_chip_widths(cx, tight, 400.);
        assert!(
            jira < jira_natural && pr < pr_natural,
            "below a minimum title the chips shrink to a count"
        );
        assert_eq!(
            title,
            tight - SIDEBAR_TITLE_ROW_GAP - (jira + CHIP_GAP + pr)
        );
    }

    struct TabRowBounds {
        title: Bounds<Pixels>,
        jira: Bounds<Pixels>,
        pr: Bounds<Pixels>,
        diffstat: Bounds<Pixels>,
        trailing: Bounds<Pixels>,
    }

    struct TabRowView {
        content_width: f32,
    }

    impl gpui::Render for TabRowView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let ui = crate::theme::ui_colors();
            let content_width = self.content_width;
            let line = chip_line(None);
            let head = div()
                .child(div().flex_none().w(px(SIDEBAR_FOLDER_SLOT_WIDTH)))
                .child(long_title(&line, 400.));
            let stats = crate::workspace::GitDiffStats {
                files_changed: 4,
                insertions: 1204,
                deletions: 387,
                ..Default::default()
            };
            let diffstat = render_diffstat_counts(&stats, ui)
                .debug_selector(|| "diffstat".into())
                .into_any_element();
            let lane = Lane::Agent(SidebarAgentSummary {
                state: SidebarAgentState::NeedsInput,
                count: 1,
                tint: None,
                fork: None,
            });
            let close = sidebar_hover_revealed_glyph_button(
                SharedString::from("tab-close-7"),
                "icons/close.svg",
                "Close tab".into(),
                1.,
                SIDEBAR_TITLE_ROW_GAP,
                ui,
            );
            let lane_slot = render_lane_slot(Some(lane), "tab-7", |_| SharedString::default(), ui);
            let trailing = sidebar_row_trailing(close, Some(lane_slot), 1.)
                .debug_selector(|| "trailing".into());
            div().child(sidebar_title_row(
                content_width,
                line.line(head, Some(diffstat)),
                trailing,
            ))
        }
    }

    fn tab_row_bounds(cx: &mut gpui::TestAppContext, content_width: f32) -> TabRowBounds {
        let (_, cx) = cx.add_window_view(move |_, _| TabRowView { content_width });
        cx.run_until_parked();
        TabRowBounds {
            title: bounds_of(cx, "title"),
            jira: bounds_of(cx, "fork-chip-jira-7"),
            pr: bounds_of(cx, "fork-chip-pr-7"),
            diffstat: bounds_of(cx, "diffstat"),
            trailing: bounds_of(cx, "trailing"),
        }
    }

    #[gpui::test]
    fn chips_never_reach_under_the_status_badge_or_the_close_button(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let wide = tab_row_bounds(cx, 600.);
        assert!(
            wide.trailing.size.width > px(0.),
            "the trailing slot is drawn"
        );
        assert!(wide.diffstat.size.width > px(0.), "the diffstat is drawn");
        assert!(wide.diffstat.right() <= wide.trailing.left());
        let full_jira = wide.jira.size.width;
        let full_pr = wide.pr.size.width;

        let minimum = sidebar_workspace_row_content_width(240.);
        for content_width in [minimum, 240., 320.] {
            let row = tab_row_bounds(cx, content_width);
            assert!(
                row.jira.size.width > px(0.) && row.pr.size.width > px(0.),
                "both chips are drawn at {content_width}"
            );
            assert!(
                row.jira.size.width < full_jira && row.pr.size.width < full_pr,
                "the chips are compact at {content_width}"
            );
            assert!(
                row.jira.right() <= row.trailing.left() && row.pr.right() <= row.trailing.left(),
                "the Jira chip ends at {} and the PR chip at {}, past the trailing slot at {}, at {content_width}",
                row.jira.right().as_f32(),
                row.pr.right().as_f32(),
                row.trailing.left().as_f32(),
            );
            assert!(row.title.left() < row.jira.left());
        }
    }

    fn drawn_menu(cx: &mut gpui::VisualTestContext, anchor: Option<&MenuAnchor>) -> bool {
        cx.draw(
            point(px(0.), px(0.)),
            size(
                AvailableSpace::Definite(px(600.)),
                AvailableSpace::Definite(px(SIDEBAR_ROW_LINE_HEIGHT)),
            ),
            |_, _| {
                let menu = anchor.map(|anchor| ChipLineMenu {
                    chip: 0,
                    anchor: anchor.clone(),
                    element: div()
                        .w(px(40.))
                        .h(px(10.))
                        .debug_selector(|| "menu".into())
                        .into_any_element(),
                });
                let line = chip_line(menu);
                let head = div().child(long_title(&line, 80.));
                sidebar_title_row(600., line.line(head, None), div())
            },
        );
        cx.run_until_parked();
        cx.debug_bounds("menu").is_some()
    }

    #[gpui::test]
    fn a_menu_its_chip_stopped_drawing_does_not_reopen_by_itself(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let anchor = MenuAnchor::default();
        assert!(drawn_menu(cx, Some(&anchor)), "a fresh menu is drawn");
        assert!(drawn_menu(cx, Some(&anchor)), "and stays while it is drawn");
        assert!(!drawn_menu(cx, None));
        assert!(
            !drawn_menu(cx, Some(&anchor)),
            "it does not come back once a frame went without it"
        );
        assert!(!anchor.live());
        assert!(
            drawn_menu(cx, Some(&MenuAnchor::default())),
            "a new click opens it again"
        );
    }
}
