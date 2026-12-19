use std::path::Path;

use crate::dot::{CLAUDE_RUNTIME_SLUG, Dot};
use crate::state_files::read_dot;
use paneflow_host::program_status::DeclaredStatus;

const SESSION_ENDING_HOOKS: [&str; 4] = ["SessionEnd", "Exit", "ai.session_end", "ai.exit"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DotOverride {
    dot: Option<Dot>,
    declaration: Option<DeclaredStatus>,
    hook_session: Option<String>,
}

impl DotOverride {
    pub fn set(&mut self, dot: Option<Dot>) -> bool {
        if self.dot == dot {
            return false;
        }
        self.dot = dot;
        self.declaration = dot.map(|dot| DeclaredStatus {
            state: dot.declared_state().to_string(),
            kind: None,
            progress: None,
            app: String::new(),
            title: String::new(),
            message: String::new(),
        });
        true
    }

    pub fn dot(&self) -> Option<Dot> {
        self.dot
    }

    pub fn hook_session(&self) -> Option<&str> {
        self.hook_session.as_deref()
    }

    pub fn declaration(&self) -> Option<&DeclaredStatus> {
        self.declaration.as_ref()
    }

    pub fn with_last_hook(
        mut self,
        hook_event_name: Option<&str>,
        provider_session_id: Option<&str>,
    ) -> Self {
        if hook_event_name.is_some_and(|name| SESSION_ENDING_HOOKS.contains(&name)) {
            self.hook_session = None;
        } else if let Some(session_id) = provider_session_id.filter(|id| !id.is_empty()) {
            self.hook_session = Some(session_id.to_string());
        }
        self
    }

    pub fn follow(
        &mut self,
        dir: Option<&Path>,
        foreground_slug: Option<&str>,
        running: bool,
        session_id: Option<&str>,
    ) -> bool {
        let claude = running && foreground_slug == Some(CLAUDE_RUNTIME_SLUG);
        let session_id = session_id.or(self.hook_session.as_deref());
        let dot = match (dir, session_id) {
            (Some(dir), Some(session_id)) if claude => read_dot(dir, session_id),
            _ => None,
        };
        self.set(dot)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_override_declares_the_dots_state() {
        let mut dot_override = DotOverride::default();
        assert!(dot_override.set(Some(Dot::Done)));
        let declared = dot_override.declaration().unwrap();
        assert_eq!(declared.state, "done");
        assert_eq!(declared.kind, None);
        assert_eq!(declared.progress, None);
        assert!(declared.app.is_empty());
        assert!(declared.title.is_empty());
        assert!(declared.message.is_empty());
        assert!(!dot_override.set(Some(Dot::Done)));
        assert!(dot_override.set(None));
        assert!(dot_override.declaration().is_none());
        assert_eq!(dot_override.dot(), None);
    }

    #[test]
    fn waiting_declares_blocked_and_background_declares_working() {
        let mut dot_override = DotOverride::default();
        dot_override.set(Some(Dot::Waiting));
        assert_eq!(dot_override.declaration().unwrap().state, "blocked");
        dot_override.set(Some(Dot::Background));
        assert_eq!(dot_override.declaration().unwrap().state, "working");
    }

    fn write_main(dir: &Path, session_id: &str, state: &str) {
        std::fs::write(dir.join(format!("{session_id}.main")), state).unwrap();
    }

    #[test]
    fn follow_reads_the_dot_of_a_running_claude_session() {
        let dots = tempfile::tempdir().unwrap();
        write_main(dots.path(), "S1", "working\n");
        let mut dot_override = DotOverride::default();
        assert!(dot_override.follow(
            Some(dots.path()),
            Some(CLAUDE_RUNTIME_SLUG),
            true,
            Some("S1")
        ));
        assert_eq!(dot_override.dot(), Some(Dot::Working));
        assert_eq!(dot_override.declaration().unwrap().state, "working");
        assert!(!dot_override.follow(
            Some(dots.path()),
            Some(CLAUDE_RUNTIME_SLUG),
            true,
            Some("S1")
        ));
    }

    #[test]
    fn follow_clears_the_dot_outside_a_running_claude_session() {
        let dots = tempfile::tempdir().unwrap();
        write_main(dots.path(), "S1", "waiting");
        let running_claude = |dot_override: &mut DotOverride| {
            dot_override.follow(
                Some(dots.path()),
                Some(CLAUDE_RUNTIME_SLUG),
                true,
                Some("S1"),
            );
            assert_eq!(dot_override.dot(), Some(Dot::Waiting));
        };
        let mut dot_override = DotOverride::default();
        running_claude(&mut dot_override);
        dot_override.follow(
            Some(dots.path()),
            Some(CLAUDE_RUNTIME_SLUG),
            false,
            Some("S1"),
        );
        assert_eq!(dot_override.dot(), None, "an exited session");
        running_claude(&mut dot_override);
        dot_override.follow(Some(dots.path()), Some("codex"), true, Some("S1"));
        assert_eq!(dot_override.dot(), None, "another agent in the foreground");
        running_claude(&mut dot_override);
        dot_override.follow(Some(dots.path()), None, true, Some("S1"));
        assert_eq!(dot_override.dot(), None, "Claude left the foreground");
        running_claude(&mut dot_override);
        dot_override.follow(None, Some(CLAUDE_RUNTIME_SLUG), true, Some("S1"));
        assert_eq!(dot_override.dot(), None, "no state folder");
        running_claude(&mut dot_override);
        dot_override.follow(Some(dots.path()), Some(CLAUDE_RUNTIME_SLUG), true, None);
        assert_eq!(dot_override.dot(), None, "no Claude session id");
        assert!(dot_override.declaration().is_none());
    }

    fn follow_without_a_live_id(dots: &Path, dot_override: DotOverride) -> Option<Dot> {
        let mut dot_override = dot_override;
        dot_override.follow(Some(dots), Some(CLAUDE_RUNTIME_SLUG), true, None);
        dot_override.dot()
    }

    #[test]
    fn follow_falls_back_to_the_hook_session_and_prefers_the_live_one() {
        let dots = tempfile::tempdir().unwrap();
        write_main(dots.path(), "S1", "waiting");
        write_main(dots.path(), "S2", "done");
        let mut dot_override = DotOverride::default().with_last_hook(Some("Stop"), Some("S1"));
        dot_override.follow(Some(dots.path()), Some(CLAUDE_RUNTIME_SLUG), true, None);
        assert_eq!(dot_override.dot(), Some(Dot::Waiting));
        dot_override.follow(
            Some(dots.path()),
            Some(CLAUDE_RUNTIME_SLUG),
            true,
            Some("S2"),
        );
        assert_eq!(dot_override.dot(), Some(Dot::Done));
    }

    #[test]
    fn a_hook_without_a_session_keeps_the_one_it_had() {
        let dots = tempfile::tempdir().unwrap();
        write_main(dots.path(), "S1", "working");
        write_main(dots.path(), "S2", "error");
        let held = DotOverride::default().with_last_hook(Some("Stop"), Some("S1"));
        for kept in [
            held.clone().with_last_hook(None, None),
            held.clone().with_last_hook(Some("Notification"), None),
            held.clone().with_last_hook(Some("Notification"), Some("")),
        ] {
            assert_eq!(
                follow_without_a_live_id(dots.path(), kept),
                Some(Dot::Working)
            );
        }
        assert_eq!(
            follow_without_a_live_id(
                dots.path(),
                held.with_last_hook(Some("SessionStart"), Some("S2"))
            ),
            Some(Dot::Error)
        );
        assert_eq!(
            follow_without_a_live_id(
                dots.path(),
                DotOverride::default().with_last_hook(None, None)
            ),
            None
        );
    }

    #[test]
    fn a_hook_that_ends_the_session_forgets_its_id() {
        let dots = tempfile::tempdir().unwrap();
        write_main(dots.path(), "S1", "waiting");
        let held = DotOverride::default().with_last_hook(Some("Stop"), Some("S1"));
        for ending in ["SessionEnd", "Exit", "ai.session_end", "ai.exit"] {
            let ended = held.clone().with_last_hook(Some(ending), Some("S1"));
            assert_eq!(
                follow_without_a_live_id(dots.path(), ended),
                None,
                "{ending}"
            );
        }
        let restarted = DotOverride::default().with_last_hook(Some("SessionEnd"), Some("S1"));
        assert_eq!(follow_without_a_live_id(dots.path(), restarted), None);
    }
}
