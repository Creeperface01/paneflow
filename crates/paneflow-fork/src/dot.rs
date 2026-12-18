use serde::{Deserialize, Serialize};

pub const CLAUDE_RUNTIME_SLUG: &str = "claude-code";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dot {
    New,
    Done,
    Background,
    Working,
    Error,
    Waiting,
}

impl Dot {
    pub const ALL: [Dot; 6] = [
        Dot::New,
        Dot::Done,
        Dot::Background,
        Dot::Working,
        Dot::Error,
        Dot::Waiting,
    ];

    pub fn parse(word: &str) -> Option<Dot> {
        match word.trim() {
            "new" => Some(Dot::New),
            "done" => Some(Dot::Done),
            "background" => Some(Dot::Background),
            "working" => Some(Dot::Working),
            "error" => Some(Dot::Error),
            "waiting" => Some(Dot::Waiting),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Dot::New => "new",
            Dot::Done => "done",
            Dot::Background => "background",
            Dot::Working => "working",
            Dot::Error => "error",
            Dot::Waiting => "waiting",
        }
    }

    pub fn declared_state(self) -> &'static str {
        match self {
            Dot::New => "idle",
            Dot::Done => "done",
            Dot::Background | Dot::Working => "working",
            Dot::Error => "error",
            Dot::Waiting => "blocked",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Dot::New => "New / idle",
            Dot::Done => "Done",
            Dot::Background => "Background task running",
            Dot::Working => "Working",
            Dot::Error => "Error",
            Dot::Waiting => "Needs you",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_every_hook_word_and_nothing_else() {
        for (word, dot) in [
            ("new", Dot::New),
            ("working", Dot::Working),
            ("waiting", Dot::Waiting),
            ("done", Dot::Done),
            ("background", Dot::Background),
            ("error", Dot::Error),
        ] {
            assert_eq!(Dot::parse(word), Some(dot));
            assert_eq!(dot.wire(), word);
        }
        assert_eq!(Dot::parse("  done\n"), Some(Dot::Done));
        assert_eq!(Dot::parse("busy"), None);
        assert_eq!(Dot::parse(""), None);
    }

    #[test]
    fn urgency_runs_waiting_error_working_background_done_new() {
        let mut dots = [
            Dot::Working,
            Dot::New,
            Dot::Waiting,
            Dot::Done,
            Dot::Error,
            Dot::Background,
        ];
        dots.sort();
        assert_eq!(
            dots,
            [
                Dot::New,
                Dot::Done,
                Dot::Background,
                Dot::Working,
                Dot::Error,
                Dot::Waiting
            ]
        );
    }

    #[test]
    fn each_dot_declares_a_state_paneflow_understands() {
        assert_eq!(
            Dot::ALL.map(Dot::declared_state),
            ["idle", "done", "working", "working", "error", "blocked"]
        );
        assert_eq!(
            Dot::ALL.map(Dot::tooltip),
            [
                "New / idle",
                "Done",
                "Background task running",
                "Working",
                "Error",
                "Needs you"
            ]
        );
    }
}
