use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Styled, div, prelude::*, px,
};

use crate::PaneFlowApp;
use crate::app::fork_jira::TokenSource;
use crate::settings::components::{
    CARD_PADDING_X, SETTINGS_CONTROL_CORNER_RADIUS, destructive_color, raised_button, raised_skin,
    soft_button,
};
use crate::settings::search::{self, Block, SearchCard, SettingCopy};
use crate::settings::tabs::agents::{editor_row, input_box};
use crate::ui_primitives::{AccessibleControlExt, LABEL_SM};

const CONTROL_WIDTH: f32 = 300.;

pub(crate) const SITE: SettingCopy = SettingCopy {
    title: "Site",
    description: "Your Jira Cloud address.",
};
pub(crate) const EMAIL: SettingCopy = SettingCopy {
    title: "Email",
    description: "The email of your Atlassian account.",
};
pub(crate) const API_TOKEN: SettingCopy = SettingCopy {
    title: "API token",
    description: "Create one at id.atlassian.com > Security > API tokens.",
};
pub(crate) const ISSUE_FILTER: SettingCopy = SettingCopy {
    title: "Issue filter (JQL)",
    description: "Which issues PaneFlow lists from Jira.",
};
pub(crate) const FIRST_MESSAGE: SettingCopy = SettingCopy {
    title: "First message",
    description: "{key} and {summary} are filled in.",
};
pub(crate) const JIRA_COPIES: &[&SettingCopy] =
    &[&SITE, &EMAIL, &API_TOKEN, &ISSUE_FILTER, &FIRST_MESSAGE];
pub(crate) const JIRA_HEADERS: &[&str] = &["Jira"];

const SAVED_IN_KEYCHAIN: &str = "Saved in the system keychain";
const IGNORED_ENV_TOKEN: &str =
    "PANEFLOW_JIRA_API_TOKEN is ignored: set PANEFLOW_JIRA_SITE to this site to use it.";
const USING_ENV_TOKEN: &str = "Using PANEFLOW_JIRA_API_TOKEN from the environment.";

fn ignored_env_token_notice(saved_site: Option<&str>) -> String {
    match saved_site {
        Some(site) => {
            format!("PANEFLOW_JIRA_API_TOKEN is ignored: set PANEFLOW_JIRA_SITE={site} to use it.")
        }
        None => IGNORED_ENV_TOKEN.to_string(),
    }
}

impl PaneFlowApp {
    pub(crate) fn render_fork_jira_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = crate::theme::ui_colors();
        let jira = &self.fork_jira;
        let input = |entity, mono| {
            div()
                .w(px(CONTROL_WIDTH))
                .child(input_box(entity, mono, ui))
        };

        let rows: [(&SettingCopy, AnyElement); 5] = [
            (
                &SITE,
                input(jira.site_input.clone(), false).into_any_element(),
            ),
            (
                &EMAIL,
                input(jira.email_input.clone(), false).into_any_element(),
            ),
            (&API_TOKEN, self.render_fork_jira_token(ui, cx)),
            (
                &ISSUE_FILTER,
                input(jira.jql_input.clone(), true).into_any_element(),
            ),
            (
                &FIRST_MESSAGE,
                input(jira.first_message_input.clone(), false).into_any_element(),
            ),
        ];
        let whole_section = JIRA_HEADERS
            .iter()
            .any(|header| search::text_matches(header, &search::active_query()));
        let mut card = SearchCard::new(ui);
        for (copy, control) in rows {
            let row = editor_row(copy.title, copy.description, control, ui);
            card = if whole_section {
                card.fixed(row)
            } else {
                card.row(copy, row)
            };
        }
        let card = card.fixed(self.render_fork_jira_footer(ui, cx));

        Block::new("Jira").card(card).finish()
    }

    fn render_fork_jira_token(
        &self,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let controls = self.render_fork_jira_token_controls(ui, cx);
        if !self.fork_jira.env_token_ignored() {
            return controls;
        }
        div()
            .w(px(CONTROL_WIDTH))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(LABEL_SM)
                    .text_color(ui.muted)
                    .child(ignored_env_token_notice(
                        self.fork_jira.settings.valid_site(),
                    )),
            )
            .child(controls)
            .into_any_element()
    }

    fn render_fork_jira_token_controls(
        &self,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let jira = &self.fork_jira;
        let row = div()
            .w(px(CONTROL_WIDTH))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.));
        let note = |text: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .text_size(LABEL_SM)
                .text_color(ui.muted)
                .child(text)
        };
        match jira.token_source {
            TokenSource::Env => row.child(note(USING_ENV_TOKEN)).into_any_element(),
            TokenSource::Keychain if !jira.replacing_token => row
                .child(note(SAVED_IN_KEYCHAIN))
                .child(soft_button(
                    "fork-jira-token-replace",
                    "Replace",
                    ui,
                    cx.listener(|this, _: &ClickEvent, _w, cx| {
                        this.fork_jira_replace_token(cx);
                    }),
                ))
                .child(soft_button(
                    "fork-jira-token-remove",
                    "Remove",
                    ui,
                    cx.listener(|this, _: &ClickEvent, _w, cx| {
                        this.fork_jira_remove_token(cx);
                    }),
                ))
                .into_any_element(),
            TokenSource::Keychain | TokenSource::None => row
                .child(div().flex_1().min_w_0().child(input_box(
                    jira.token_input.clone(),
                    true,
                    ui,
                )))
                .when(jira.replacing_token, |row| {
                    row.child(soft_button(
                        "fork-jira-token-keep",
                        "Cancel",
                        ui,
                        cx.listener(|this, _: &ClickEvent, _w, cx| {
                            this.fork_jira_keep_token(cx);
                        }),
                    ))
                })
                .child(
                    raised_button("fork-jira-token-save", "Save", ui.text, ui.base).on_click(
                        cx.listener(|this, _: &ClickEvent, _w, cx| {
                            this.fork_jira_save_token(cx);
                        }),
                    ),
                )
                .into_any_element(),
        }
    }

    fn render_fork_jira_footer(
        &self,
        ui: crate::theme::UiColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let jira = &self.fork_jira;
        let can_test = self.fork_jira_connected() && !jira.testing;
        let test = raised_skin(
            div()
                .id("fork-jira-test")
                .flex_shrink_0()
                .px(px(10.))
                .py(px(4.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui.text),
            "fork-jira-test-squircle",
            SETTINGS_CONTROL_CORNER_RADIUS,
            ui.subtle,
            can_test,
        )
        .accessible_control(gpui::accesskit::Role::Button, "Test connection")
        .child("Test connection")
        .when(can_test, |button| {
            button.on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                this.fork_jira_test_connection(cx);
            }))
        });
        let save = raised_button("fork-jira-save", "Save", ui.text, ui.base).on_click(cx.listener(
            |this, _: &ClickEvent, _w, cx| {
                this.fork_jira_save_settings(cx);
            },
        ));
        let notice_color = if jira.notice_is_error {
            destructive_color()
        } else {
            ui.muted
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(CARD_PADDING_X))
            .py(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(LABEL_SM)
                    .text_color(notice_color)
                    .children(jira.settings_notice.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .child(test)
                    .child(save),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ignored_token_notice_names_the_saved_site() {
        assert_eq!(
            ignored_env_token_notice(Some("https://cxm.atlassian.net")),
            "PANEFLOW_JIRA_API_TOKEN is ignored: set PANEFLOW_JIRA_SITE=https://cxm.atlassian.net to use it."
        );
    }

    #[test]
    fn the_ignored_token_notice_without_a_saved_site_stays_general() {
        assert_eq!(
            ignored_env_token_notice(None),
            "PANEFLOW_JIRA_API_TOKEN is ignored: set PANEFLOW_JIRA_SITE to this site to use it."
        );
    }
}
