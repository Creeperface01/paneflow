use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const DEBOUNCE: Duration = Duration::from_millis(100);

static WATCHERS: Mutex<Vec<RecommendedWatcher>> = Mutex::new(Vec::new());

pub fn watch_state_dir(dir: &Path, on_change: impl Fn() + Send + 'static) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let (sender, receiver) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
        if let Ok(event) = result
            && !matches!(event.kind, EventKind::Access(_))
        {
            let _ = sender.send(event);
        }
    })
    .map_err(io::Error::other)?;
    watcher
        .watch(dir, RecursiveMode::NonRecursive)
        .map_err(io::Error::other)?;
    std::thread::Builder::new()
        .name("fork-state-watch".to_string())
        .spawn(move || {
            while receiver.recv().is_ok() {
                std::thread::sleep(DEBOUNCE);
                while receiver.try_recv().is_ok() {}
                on_change();
            }
        })?;
    WATCHERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(watcher);
    Ok(())
}

pub fn follow_state_dir<T: Send + Sync + 'static>(
    dir: &Path,
    target: &Arc<T>,
    on_change: fn(&Arc<T>),
) -> bool {
    let target = Arc::downgrade(target);
    let watched = watch_state_dir(dir, move || {
        if let Some(target) = target.upgrade() {
            on_change(&target);
        }
    });
    match watched {
        Ok(()) => true,
        Err(error) => {
            log::warn!(
                "paneflow-fork: cannot watch the dot folder {}: {error}",
                dir.display()
            );
            false
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    #[test]
    fn the_watcher_creates_a_missing_folder_and_fires_on_a_renamed_write() {
        let tempdir = tempfile::tempdir().unwrap();
        let dir = tempdir.path().join("zed-thread-status");
        let (sender, receiver) = mpsc::channel();
        watch_state_dir(&dir, move || {
            let _ = sender.send(());
        })
        .unwrap();
        assert!(dir.is_dir());
        std::fs::write(dir.join("S1.main.tmp"), "done").unwrap();
        std::fs::rename(dir.join("S1.main.tmp"), dir.join("S1.main")).unwrap();
        assert!(receiver.recv_timeout(Duration::from_secs(10)).is_ok());
    }

    #[test]
    fn a_burst_of_writes_fires_a_few_times_not_twenty() {
        let tempdir = tempfile::tempdir().unwrap();
        let dir = tempdir.path().to_path_buf();
        let count = Arc::new(AtomicUsize::new(0));
        let (sender, receiver) = mpsc::channel();
        let counter = Arc::clone(&count);
        watch_state_dir(&dir, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = sender.send(());
        })
        .unwrap();
        for index in 0..20 {
            let temporary = dir.join(format!("S{index}.main.tmp"));
            std::fs::write(&temporary, "working").unwrap();
            std::fs::rename(&temporary, dir.join(format!("S{index}.main"))).unwrap();
        }
        assert!(receiver.recv_timeout(Duration::from_secs(10)).is_ok());
        std::thread::sleep(Duration::from_millis(500));
        let fired = count.load(Ordering::SeqCst);
        assert!((1..=3).contains(&fired), "fired {fired} times");
    }

    #[test]
    fn reading_the_folder_does_not_fire_the_watcher() {
        let tempdir = tempfile::tempdir().unwrap();
        let dir = tempdir.path().to_path_buf();
        std::fs::write(dir.join("S1.main"), "done").unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        watch_state_dir(&dir, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        for _ in 0..30 {
            let _ = std::fs::read_dir(&dir).unwrap().count();
            let _ = std::fs::read_to_string(dir.join("S1.main")).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_followed_target_hears_a_change() {
        let tempdir = tempfile::tempdir().unwrap();
        let (sender, receiver) = mpsc::channel();
        let target = Arc::new(sender);
        assert!(follow_state_dir(tempdir.path(), &target, |sender| {
            let _ = sender.send(());
        }));
        std::fs::write(tempdir.path().join("S1.main"), "waiting").unwrap();
        assert!(receiver.recv_timeout(Duration::from_secs(10)).is_ok());
    }

    #[test]
    fn a_dropped_target_is_neither_kept_alive_nor_called() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let tempdir = tempfile::tempdir().unwrap();
        let dropped = Arc::new(());
        assert!(follow_state_dir(tempdir.path(), &dropped, |_| {
            CALLS.fetch_add(1, Ordering::SeqCst);
        }));
        let held = Arc::downgrade(&dropped);
        drop(dropped);
        assert!(
            held.upgrade().is_none(),
            "the watcher holds no strong reference"
        );
        let (sender, receiver) = mpsc::channel();
        let live = Arc::new(sender);
        assert!(follow_state_dir(tempdir.path(), &live, |sender| {
            let _ = sender.send(());
        }));
        std::fs::write(tempdir.path().join("S1.main"), "done").unwrap();
        assert!(receiver.recv_timeout(Duration::from_secs(10)).is_ok());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_unwatchable_folder_is_reported_and_not_fatal() {
        let tempdir = tempfile::tempdir().unwrap();
        let file = tempdir.path().join("not-a-folder");
        std::fs::write(&file, "").unwrap();
        assert!(!follow_state_dir(
            &file.join("zed-thread-status"),
            &Arc::new(()),
            |_| {}
        ));
    }
}
