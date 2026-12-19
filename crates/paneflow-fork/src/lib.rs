mod declaration;
mod dot;
mod last_dots;
mod state_files;
mod watch;

pub use declaration::DotOverride;
pub use dot::{CLAUDE_RUNTIME_SLUG, Dot};
pub use last_dots::{
    LAST_DOTS_CAP, LastDots, last_dot, last_dots_path_in, note_last_dot, read_last_dots,
    spawn_last_dots_writer, write_last_dots,
};
pub use state_files::{file_key, read_dot, state_dir, state_dir_from};
pub use watch::{follow_state_dir, watch_state_dir};

pub const UPDATES_DISABLED: bool = true;
