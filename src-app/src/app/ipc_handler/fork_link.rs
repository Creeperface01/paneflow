use gpui::{App, Context};
use paneflow_config::schema::SessionId;
use paneflow_fork::transcript::{TRANSCRIPT_TAIL_BYTES, latest_cwd, read_tail};
use paneflow_fork::{JiraKey, LinkSource, LinkValue, PrUrl};

use super::METHOD_STOP;
use super::agent_frames::is_interrupt_lifecycle_event;
use super::jsonrpc::JsonRpcError;
use super::surface_methods::{find_terminal_by_surface_id, tab_for_surface};
use super::transcript::read_transcript_path;
use crate::PaneFlowApp;
use crate::app::fork_links::claude_conversation;
use crate::workspace::Workspace;

const VALUE_ECHO_CHARS: usize = 80;

fn text<'a>(params: &'a serde_json::Value, key: &str) -> &'a str {
    params
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
}

fn echoed(value: &str) -> String {
    value.chars().take(VALUE_ECHO_CHARS).collect()
}

pub(super) fn link_request(
    params: &serde_json::Value,
) -> Result<(String, LinkValue), JsonRpcError> {
    let session = text(params, "scope_session").trim();
    if session.is_empty() {
        return Err(JsonRpcError::invalid_params(
            "'scope_session' must be the calling pane's session id",
        ));
    }
    let raw = text(params, "value");
    let value = match text(params, "kind") {
        "jira" => JiraKey::parse(raw).map(LinkValue::Jira).ok_or_else(|| {
            JsonRpcError::invalid_params(format!(
                "not a Jira issue key or issue URL: {}",
                echoed(raw)
            ))
        })?,
        "pr" => PrUrl::parse(raw).map(LinkValue::Pr).ok_or_else(|| {
            JsonRpcError::invalid_params(format!(
                "not a pull request on github.com or a host gh is logged into: {}",
                echoed(raw)
            ))
        })?,
        _ => {
            return Err(JsonRpcError::invalid_params(
                "'kind' must be \"jira\" or \"pr\"",
            ));
        }
    };
    Ok((session.to_string(), value))
}

pub(super) fn calling_conversation(
    workspaces: &[Workspace],
    session: &str,
    cx: &App,
) -> Result<(u64, String), JsonRpcError> {
    let session = SessionId::parse(session)
        .map_err(|_| JsonRpcError::invalid_params("this pane is not open in PaneFlow"))?;
    let terminal = workspaces
        .iter()
        .flat_map(Workspace::collect_panes)
        .find_map(|pane| {
            pane.read(cx)
                .terminals()
                .find(|terminal| terminal.read(cx).terminal.session_id == session)
                .cloned()
        })
        .ok_or_else(|| JsonRpcError::invalid_params("this pane is not open in PaneFlow"))?;
    let conversation = claude_conversation(&terminal, cx)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            JsonRpcError::invalid_params("no Claude conversation runs in this pane yet")
        })?;
    Ok((terminal.entity_id().as_u64(), conversation))
}

fn kind_name(value: &LinkValue) -> &'static str {
    match value {
        LinkValue::Jira(_) => "jira",
        LinkValue::Pr(_) => "pr",
    }
}

fn linked_text(value: &LinkValue) -> String {
    match value {
        LinkValue::Jira(key) => key.as_str().to_string(),
        LinkValue::Pr(url) => url.url(),
    }
}

fn tab_title(workspaces: &[Workspace], surface: u64, cx: &App) -> String {
    workspaces
        .iter()
        .find_map(|workspace| {
            let (idx, _) = tab_for_surface(workspace, surface, cx)?;
            workspace.tabs().get(idx).map(|tab| tab.title().to_string())
        })
        .unwrap_or_default()
}

impl PaneFlowApp {
    pub(crate) fn fork_handle_link(
        &mut self,
        params: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        let outcome = link_request(params).and_then(|(session, value)| {
            let (surface, conversation) = calling_conversation(&self.workspaces, &session, cx)?;
            Ok((surface, conversation, value))
        });
        let (surface, conversation, value) = match outcome {
            Ok(found) => found,
            Err(error) => return error.into_value(),
        };
        let added = self
            .fork_links
            .store_mut()
            .entry(&conversation)
            .add(value.clone(), LinkSource::Claude);
        if added {
            self.fork_persist_links(cx);
        }
        cx.notify();
        serde_json::json!({
            "linked": linked_text(&value),
            "kind": kind_name(&value),
            "added": added,
            "tab": tab_title(&self.workspaces, surface, cx),
        })
    }
}

impl PaneFlowApp {
    pub(super) fn fork_agent_frame(
        &mut self,
        method: &str,
        params: &serde_json::Value,
        surface_id: u64,
        cx: &mut Context<Self>,
    ) {
        if method != METHOD_STOP || is_interrupt_lifecycle_event(params) {
            return;
        }
        let Some(path) = read_transcript_path(params) else {
            return;
        };
        let Some(terminal) = find_terminal_by_surface_id(&self.workspaces, surface_id, cx) else {
            return;
        };
        let Some(conversation) = claude_conversation(&terminal, cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let folder = smol::unblock(move || {
                read_tail(&path, TRANSCRIPT_TAIL_BYTES)
                    .ok()
                    .and_then(|tail| latest_cwd(&tail))
            })
            .await;
            let _ = this.update(cx, |app, cx| {
                if let Some(folder) = folder
                    && app.fork_links.set_folder(&conversation, &folder)
                {
                    app.fork_persist_links(cx);
                }
                app.fork_follow_folder(&conversation, surface_id, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LayoutTree;
    use crate::terminal::TerminalView;
    use paneflow_config::schema::AgentSessionRef;

    fn message(error: JsonRpcError) -> String {
        assert_eq!(error.code, JsonRpcError::INVALID_PARAMS);
        error.message
    }

    fn request(session: &str, kind: &str, value: &str) -> serde_json::Value {
        serde_json::json!({ "scope_session": session, "kind": kind, "value": value })
    }

    #[test]
    fn link_request_reports_each_bad_input() {
        assert_eq!(
            message(link_request(&request("", "jira", "CXM-1")).unwrap_err()),
            "'scope_session' must be the calling pane's session id"
        );
        assert_eq!(
            message(link_request(&request("  ", "jira", "CXM-1")).unwrap_err()),
            "'scope_session' must be the calling pane's session id"
        );
        assert_eq!(
            message(link_request(&serde_json::json!({ "kind": "jira" })).unwrap_err()),
            "'scope_session' must be the calling pane's session id"
        );
        assert_eq!(
            message(link_request(&request("s", "issue", "CXM-1")).unwrap_err()),
            "'kind' must be \"jira\" or \"pr\""
        );
        assert_eq!(
            message(link_request(&request("s", "jira", "not a key")).unwrap_err()),
            "not a Jira issue key or issue URL: not a key"
        );
        assert_eq!(
            message(link_request(&request("s", "pr", "https://github.com/o/r")).unwrap_err()),
            "not a pull request on github.com or a host gh is logged into: https://github.com/o/r"
        );
        let long = "x".repeat(200);
        assert_eq!(
            message(link_request(&request("s", "jira", &long)).unwrap_err()),
            format!("not a Jira issue key or issue URL: {}", "x".repeat(80))
        );

        let (session, jira) = link_request(&request("s", "jira", "cxmdev-7")).expect("jira");
        assert_eq!(session, "s");
        assert_eq!(linked_text(&jira), "CXMDEV-7");
        assert_eq!(kind_name(&jira), "jira");
        let (_, pr) =
            link_request(&request("s", "pr", "https://github.com/o/r/pull/3/files")).expect("pr");
        assert_eq!(linked_text(&pr), "https://github.com/o/r/pull/3");
        assert_eq!(kind_name(&pr), "pr");
    }

    #[gpui::test]
    fn a_link_lands_on_the_calling_panes_conversation_only(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;

        let cx = cx.add_empty_window();
        let session_a = SessionId::new();
        let session_b = SessionId::new();
        let conversation_a = "11111111-1111-4111-8111-111111111111";
        let conversation_b = "22222222-2222-4222-8222-222222222222";
        let make = |cx: &mut gpui::VisualTestContext, session: &SessionId, conversation: &str| {
            let terminal = cx.new(|cx| TerminalView::display_only_for_test(1, cx));
            terminal.update(cx, |view, _| {
                view.terminal.session_id = session.clone();
                view.restore_agent_session(
                    Some(AgentSessionRef {
                        runtime: "com.anthropic.claude-code".into(),
                        id: conversation.into(),
                        cwd: None,
                    }),
                    false,
                );
            });
            let surface = terminal.entity_id().as_u64();
            let pane = cx.new(|cx| crate::pane::Pane::new(terminal, 1, cx));
            (pane, surface)
        };
        let (pane_a, surface_a) = make(cx, &session_a, conversation_a);
        let (pane_b, surface_b) = make(cx, &session_b, conversation_b);
        let workspaces = vec![Workspace::restored_with_id(
            1,
            "ws",
            Default::default(),
            vec![
                crate::workspace::Tab::new("alpha", Some(LayoutTree::Leaf(pane_a))),
                crate::workspace::Tab::new("beta", Some(LayoutTree::Leaf(pane_b))),
            ],
            0,
        )];

        let resolved_a =
            cx.update(|_, cx| calling_conversation(&workspaces, &session_a.to_string(), cx));
        assert_eq!(
            resolved_a.expect("session a"),
            (surface_a, conversation_a.to_string())
        );
        let resolved_b =
            cx.update(|_, cx| calling_conversation(&workspaces, &session_b.to_string(), cx));
        assert_eq!(
            resolved_b.expect("session b"),
            (surface_b, conversation_b.to_string())
        );
        assert_eq!(
            cx.update(|_, cx| tab_title(&workspaces, surface_b, cx)),
            "beta"
        );

        let unknown =
            cx.update(|_, cx| calling_conversation(&workspaces, &SessionId::new().to_string(), cx));
        assert_eq!(
            message(unknown.unwrap_err()),
            "this pane is not open in PaneFlow"
        );
        let garbage = cx.update(|_, cx| calling_conversation(&workspaces, "nonsense", cx));
        assert_eq!(
            message(garbage.unwrap_err()),
            "this pane is not open in PaneFlow"
        );
    }

    #[gpui::test]
    fn a_pane_without_a_claude_conversation_cannot_take_links(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;

        let cx = cx.add_empty_window();
        let session = SessionId::new();
        let terminal = cx.new(|cx| TerminalView::display_only_for_test(1, cx));
        terminal.update(cx, |view, _| view.terminal.session_id = session.clone());
        let pane = cx.new(|cx| crate::pane::Pane::new(terminal, 1, cx));
        let workspaces = vec![Workspace::restored_with_id(
            1,
            "ws",
            Default::default(),
            vec![crate::workspace::Tab::new(
                "t",
                Some(LayoutTree::Leaf(pane)),
            )],
            0,
        )];
        let outcome =
            cx.update(|_, cx| calling_conversation(&workspaces, &session.to_string(), cx));
        assert_eq!(
            message(outcome.unwrap_err()),
            "no Claude conversation runs in this pane yet"
        );
    }
}
