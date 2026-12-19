use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::dot::Dot;

pub const LAST_DOTS_CAP: usize = 1000;

const FILE_VERSION: u32 = 1;
const WRITE_DELAY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
struct Entry {
    dot: Dot,
    at_ms: u64,
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    dots: BTreeMap<&'a str, EntryOut>,
}

#[derive(Serialize)]
struct EntryOut {
    dot: &'static str,
    at_ms: u64,
}

#[derive(Deserialize)]
struct FileIn {
    #[serde(default)]
    dots: HashMap<String, EntryIn>,
}

#[derive(Deserialize)]
struct EntryIn {
    #[serde(default)]
    dot: Option<String>,
    #[serde(default)]
    at_ms: u64,
}

pub struct LastDots {
    entries: Mutex<HashMap<String, Entry>>,
}

impl Default for LastDots {
    fn default() -> Self {
        Self::new()
    }
}

fn drop_oldest_past_cap(entries: &mut HashMap<String, Entry>) {
    while entries.len() > LAST_DOTS_CAP {
        let oldest = entries
            .iter()
            .min_by_key(|(_, entry)| entry.at_ms)
            .map(|(id, _)| id.clone());
        match oldest {
            Some(id) => entries.remove(&id),
            None => break,
        };
    }
}

impl LastDots {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn note(&self, session_id: &str, dot: Dot, at_ms: u64) -> bool {
        let mut entries = self.lock();
        if entries
            .get(session_id)
            .is_some_and(|entry| entry.dot == dot)
        {
            return false;
        }
        entries.insert(session_id.to_string(), Entry { dot, at_ms });
        drop_oldest_past_cap(&mut entries);
        true
    }

    pub fn get(&self, session_id: &str) -> Option<Dot> {
        self.lock().get(session_id).map(|entry| entry.dot)
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    pub fn encode(&self) -> String {
        let entries = self.lock();
        let file = FileOut {
            version: FILE_VERSION,
            dots: entries
                .iter()
                .map(|(id, entry)| {
                    (
                        id.as_str(),
                        EntryOut {
                            dot: entry.dot.wire(),
                            at_ms: entry.at_ms,
                        },
                    )
                })
                .collect(),
        };
        serde_json::to_string(&file).unwrap_or_default()
    }

    pub fn decode(text: &str) -> LastDots {
        let decoded = LastDots::new();
        let Ok(file) = serde_json::from_str::<FileIn>(text) else {
            return decoded;
        };
        {
            let mut entries = decoded.lock();
            for (id, entry) in file.dots {
                if let Some(dot) = entry.dot.as_deref().and_then(Dot::parse) {
                    entries.insert(
                        id,
                        Entry {
                            dot,
                            at_ms: entry.at_ms,
                        },
                    );
                }
            }
            drop_oldest_past_cap(&mut entries);
        }
        decoded
    }

    fn adopt_missing(&self, older: &LastDots) {
        let older = older.lock();
        let mut entries = self.lock();
        for (id, entry) in older.iter() {
            entries.entry(id.clone()).or_insert(*entry);
        }
        drop_oldest_past_cap(&mut entries);
    }

    fn snapshot(&self) -> HashMap<String, Dot> {
        self.lock()
            .iter()
            .map(|(id, entry)| (id.clone(), entry.dot))
            .collect()
    }
}

pub fn last_dots_path_in(home: &Path) -> PathBuf {
    home.join("fork").join("last-dots.json")
}

pub fn read_last_dots(path: &Path) -> HashMap<String, Dot> {
    std::fs::read_to_string(path)
        .map(|text| LastDots::decode(&text).snapshot())
        .unwrap_or_default()
}

pub fn write_last_dots(path: &Path, dots: &LastDots) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, dots.encode())?;
    std::fs::rename(&temp, path)
}

struct Writer {
    dots: LastDots,
    dirty: Mutex<bool>,
    changed: Condvar,
    spawned: AtomicBool,
}

static WRITER: LazyLock<Writer> = LazyLock::new(|| Writer {
    dots: LastDots::new(),
    dirty: Mutex::new(false),
    changed: Condvar::new(),
    spawned: AtomicBool::new(false),
});

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn lock_dirty() -> MutexGuard<'static, bool> {
    WRITER
        .dirty
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn note_last_dot(session_id: &str, dot: Dot) {
    if WRITER.dots.note(session_id, dot, now_ms()) {
        *lock_dirty() = true;
        WRITER.changed.notify_one();
    }
}

pub fn last_dot(session_id: &str) -> Option<Dot> {
    WRITER.dots.get(session_id)
}

pub fn spawn_last_dots_writer(path: PathBuf) {
    if WRITER.spawned.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(text) = std::fs::read_to_string(&path) {
        WRITER.dots.adopt_missing(&LastDots::decode(&text));
    }
    let spawned = std::thread::Builder::new()
        .name("fork-last-dots".into())
        .spawn(move || {
            loop {
                let mut dirty = lock_dirty();
                while !*dirty {
                    dirty = WRITER
                        .changed
                        .wait(dirty)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                drop(dirty);
                std::thread::sleep(WRITE_DELAY);
                *lock_dirty() = false;
                if let Err(error) = write_last_dots(&path, &WRITER.dots) {
                    log::warn!("paneflow-fork: cannot save {}: {error}", path.display());
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("paneflow-fork: cannot start the last-dots writer: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noting_the_same_dot_twice_changes_nothing() {
        let dots = LastDots::new();
        assert!(dots.note("a", Dot::Done, 10));
        assert!(!dots.note("a", Dot::Done, 20));
        assert!(dots.note("a", Dot::Working, 30));
        assert_eq!(dots.get("a"), Some(Dot::Working));
        assert_eq!(dots.get("b"), None);
    }

    #[test]
    fn the_oldest_session_goes_past_the_cap() {
        let dots = LastDots::new();
        for index in 0..=LAST_DOTS_CAP {
            dots.note(&format!("s{index}"), Dot::Done, index as u64 + 1);
        }
        assert_eq!(dots.get("s0"), None);
        assert_eq!(dots.get("s1"), Some(Dot::Done));
        assert_eq!(dots.get(&format!("s{LAST_DOTS_CAP}")), Some(Dot::Done));
        assert_eq!(dots.len(), LAST_DOTS_CAP);
    }

    #[test]
    fn last_dots_round_trip_through_the_file() {
        let home = tempfile::tempdir().unwrap();
        let path = last_dots_path_in(home.path());
        assert_eq!(path, home.path().join("fork").join("last-dots.json"));
        let dots = LastDots::new();
        dots.note("a", Dot::Done, 1_797_669_398_537);
        dots.note("b", Dot::Waiting, 2);
        write_last_dots(&path, &dots).unwrap();

        let read = read_last_dots(&path);
        assert_eq!(read.len(), 2);
        assert_eq!(read["a"], Dot::Done);
        assert_eq!(read["b"], Dot::Waiting);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains(r#""a":{"dot":"done","at_ms":1797669398537}"#)
        );
    }

    #[test]
    fn a_missing_or_corrupt_file_reads_as_empty() {
        let home = tempfile::tempdir().unwrap();
        let path = last_dots_path_in(home.path());
        assert!(read_last_dots(&path).is_empty());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        assert!(read_last_dots(&path).is_empty());
        assert_eq!(LastDots::decode("").len(), 0);
    }

    #[test]
    fn an_unknown_word_is_skipped() {
        let text = r#"{"version":1,"dots":{"a":{"dot":"sleeping","at_ms":1},"b":{"dot":"error","at_ms":2},"c":{"at_ms":3}}}"#;
        let dots = LastDots::decode(text);
        assert_eq!(dots.get("a"), None);
        assert_eq!(dots.get("b"), Some(Dot::Error));
        assert_eq!(dots.get("c"), None);
    }
}
