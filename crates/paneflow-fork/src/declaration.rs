use crate::dot::Dot;
use paneflow_host::program_status::DeclaredStatus;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DotOverride {
    dot: Option<Dot>,
    declaration: Option<DeclaredStatus>,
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

    pub fn declaration(&self) -> Option<&DeclaredStatus> {
        self.declaration.as_ref()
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
}
