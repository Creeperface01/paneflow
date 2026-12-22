mod declaration;
mod dot;
pub mod jira;
mod last_dots;
mod links;
mod state_files;
mod text;
pub mod transcript;
mod watch;

pub use declaration::DotOverride;
pub use dot::{CLAUDE_RUNTIME_SLUG, Dot};
pub use last_dots::{
    LAST_DOTS_CAP, LastDots, last_dot, last_dots_path_in, note_last_dot, read_last_dots,
    spawn_last_dots_writer, write_last_dots,
};
pub use links::{
    ConversationLinks, DISMISSED_CAP, GITHUB_HOST, JiraKey, LINKS_CAP, LINKS_PER_CONVERSATION_CAP,
    Link, LinkSource, LinkStore, LinkValue, PrUrl, gh_config_hosts, jira_key_in_branch,
    links_path_in, trust_pr_hosts,
};
pub use state_files::{file_key, read_dot, state_dir, state_dir_from};
pub use text::clean_line;
pub use watch::{follow_state_dir, watch_state_dir};

pub const UPDATES_DISABLED: bool = true;
