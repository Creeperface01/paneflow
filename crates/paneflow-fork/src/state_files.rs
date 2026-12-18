use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::dot::Dot;

const STATE_FOLDER: &str = "zed-thread-status";
const MAIN_FILE_BYTE_LIMIT: u64 = 64;

pub fn state_dir() -> PathBuf {
    state_dir_from(
        std::env::var_os("ZTS_STATE_DIR"),
        std::env::var_os("TMPDIR"),
    )
}

pub fn state_dir_from(zts_state_dir: Option<OsString>, tmpdir: Option<OsString>) -> PathBuf {
    if let Some(dir) = zts_state_dir.filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    let base = tmpdir
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from("/tmp"));
    let base = base.to_string_lossy();
    PathBuf::from(format!("{}/{STATE_FOLDER}", base.trim_end_matches('/')))
}

pub fn file_key(session_id: &str) -> String {
    session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn read_dot(dir: &Path, session_id: &str) -> Option<Dot> {
    let key = file_key(session_id);
    let marker_prefix = format!("{key}.sub.");
    let has_subagent_marker = fs::read_dir(dir).ok()?.flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .starts_with(&marker_prefix)
    });
    if has_subagent_marker {
        return Some(Dot::Waiting);
    }
    let main_path = dir.join(format!("{key}.main"));
    if !fs::symlink_metadata(&main_path).ok()?.file_type().is_file() {
        return None;
    }
    read_main_file(&main_path)
}

fn read_main_file(path: &Path) -> Option<Dot> {
    let mut contents = String::new();
    open_regular_file(path)?
        .take(MAIN_FILE_BYTE_LIMIT)
        .read_to_string(&mut contents)
        .ok()?;
    Dot::parse(contents.lines().next()?)
}

fn open_regular_file(path: &Path) -> Option<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, bytes: &[u8]) {
        fs::write(dir.join(name), bytes).unwrap();
    }

    #[test]
    fn file_key_keeps_uuids_and_replaces_everything_outside_the_hook_set() {
        assert_eq!(
            file_key("13908b1a-74d4-4360-a682-0c3a0b5ee0d0"),
            "13908b1a-74d4-4360-a682-0c3a0b5ee0d0"
        );
        assert_eq!(file_key("a/b c.d"), "a_b_c_d");
    }

    #[test]
    fn state_dir_prefers_zts_state_dir_then_tmpdir_then_tmp() {
        assert_eq!(
            state_dir_from(Some("/x".into()), Some("/t/".into())),
            PathBuf::from("/x")
        );
        assert_eq!(
            state_dir_from(Some("".into()), Some("/t/".into())),
            PathBuf::from("/t/zed-thread-status")
        );
        assert_eq!(
            state_dir_from(None, None),
            PathBuf::from("/tmp/zed-thread-status")
        );
    }

    #[test]
    fn read_dot_returns_the_main_state() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "S1.main", b"working\n");
        assert_eq!(read_dot(dir.path(), "S1"), Some(Dot::Working));
    }

    #[test]
    fn read_dot_takes_only_the_first_line() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "S1.main", b"done\nextra");
        assert_eq!(read_dot(dir.path(), "S1"), Some(Dot::Done));
    }

    #[test]
    fn any_subagent_marker_makes_it_waiting() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "S1.main", b"done");
        write(dir.path(), "S1.sub.agent7", b"");
        assert_eq!(read_dot(dir.path(), "S1"), Some(Dot::Waiting));
    }

    #[test]
    fn a_marker_without_a_main_file_is_waiting() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "S1.sub.x", b"");
        assert_eq!(read_dot(dir.path(), "S1"), Some(Dot::Waiting));
    }

    #[test]
    fn missing_or_garbage_files_give_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_dot(dir.path(), "S1"), None);
        write(dir.path(), "S1.main", b"busy");
        assert_eq!(read_dot(dir.path(), "S1"), None);
        write(dir.path(), "S1.main", &[0xff, 0xfe, 0xfd]);
        assert_eq!(read_dot(dir.path(), "S1"), None);
    }

    #[test]
    fn another_sessions_marker_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "S10.sub.x", b"");
        write(dir.path(), "S1.main", b"done");
        assert_eq!(read_dot(dir.path(), "S1"), Some(Dot::Done));
    }

    #[test]
    fn read_dot_uses_the_file_key() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a_b.main", b"error");
        assert_eq!(read_dot(dir.path(), "a/b"), Some(Dot::Error));
    }

    #[test]
    fn a_main_that_is_not_a_regular_file_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("S1.main")).unwrap();
        assert_eq!(read_dot(dir.path(), "S1"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_main_that_is_a_symlink_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "target", b"working");
        std::os::unix::fs::symlink(dir.path().join("target"), dir.path().join("S1.main")).unwrap();
        assert_eq!(read_dot(dir.path(), "S1"), None);
    }

    #[cfg(unix)]
    fn make_fifo(path: &Path) {
        let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    }

    #[cfg(unix)]
    fn without_blocking(read: impl FnOnce() -> Option<Dot> + Send + 'static) -> Option<Dot> {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(read());
        });
        receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the read returns instead of blocking on a FIFO without a writer")
    }

    #[cfg(unix)]
    #[test]
    fn a_main_that_is_a_fifo_gives_none_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        make_fifo(&dir.path().join("S1.main"));
        let folder = dir.path().to_path_buf();
        assert_eq!(without_blocking(move || read_dot(&folder, "S1")), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_swapped_in_after_the_file_type_check_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("S1.main");
        make_fifo(&main);
        assert_eq!(without_blocking(move || read_main_file(&main)), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_swapped_in_after_the_file_type_check_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "target", b"working");
        let main = dir.path().join("S1.main");
        std::os::unix::fs::symlink(dir.path().join("target"), &main).unwrap();
        assert_eq!(read_main_file(&main), None);
    }

    #[test]
    fn a_regular_main_file_still_reads_after_the_file_type_check() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "S1.main", b"background\n");
        assert_eq!(
            read_main_file(&dir.path().join("S1.main")),
            Some(Dot::Background)
        );
    }

    #[test]
    fn a_long_main_file_is_read_only_up_to_its_first_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = b"done\n".to_vec();
        bytes.extend(std::iter::repeat_n(b'x', 1 << 20));
        write(dir.path(), "S1.main", &bytes);
        assert_eq!(read_dot(dir.path(), "S1"), Some(Dot::Done));
    }
}
