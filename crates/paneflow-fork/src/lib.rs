mod declaration;
mod dot;
mod state_files;
mod watch;

pub use declaration::DotOverride;
pub use dot::{CLAUDE_RUNTIME_SLUG, Dot};
pub use state_files::{file_key, read_dot, state_dir, state_dir_from};
pub use watch::{follow_state_dir, watch_state_dir};

pub const UPDATES_DISABLED: bool = true;
