use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const TRANSCRIPT_TAIL_BYTES: u64 = 256 * 1024;

pub fn read_tail(path: &Path, bytes: u64) -> std::io::Result<String> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the transcript is not a regular file",
        ));
    }
    let mut file = File::open(path)?;
    let start = metadata.len().saturating_sub(bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut buffer = Vec::new();
    file.take(bytes).read_to_end(&mut buffer)?;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

pub fn latest_cwd(tail: &str) -> Option<String> {
    tail.lines().rev().find_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        let entry = entry.as_object()?;
        if entry
            .get("isSidechain")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            return None;
        }
        entry
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .filter(|cwd| !cwd.is_empty())
            .map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_cwd_takes_the_last_main_chain_entry() {
        let tail = [
            r#"{"type":"user","cwd":"/w/first"}"#,
            r#"{"type":"assistant","cwd":"/w/second"}"#,
            r#"{"type":"assistant","isSidechain":true,"cwd":"/w/agent"}"#,
            r#"{"type":"system","cwd":""}"#,
            r#"{"type":"system"}"#,
        ]
        .join("\n");
        assert_eq!(latest_cwd(&tail).as_deref(), Some("/w/second"));
        assert_eq!(latest_cwd(r#"{"type":"user"}"#), None);
    }

    #[test]
    fn a_cut_first_line_is_ignored() {
        let tail = [
            r#"ng":"x","cwd":"/w/cut"}"#,
            r#"{"type":"user","cwd":"/w/whole"}"#,
        ]
        .join("\n");
        assert_eq!(latest_cwd(&tail).as_deref(), Some("/w/whole"));
        assert_eq!(latest_cwd(r#"ng":"x","cwd":"/w/cut"}"#), None);
    }

    #[test]
    fn latest_cwd_is_found_in_the_tail_of_a_large_transcript() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("t.jsonl");
        let filler = format!(
            "{{\"type\":\"user\",\"cwd\":\"/w/old\",\"text\":\"{}\"}}\n",
            "x".repeat(1000)
        );
        let mut content = filler.repeat(12 * 1024);
        content.push_str("{\"type\":\"assistant\",\"cwd\":\"/w/feature\"}\n");
        std::fs::write(&path, &content).expect("write");
        assert!(content.len() as u64 > 12 * 1024 * 1024);
        let tail = read_tail(&path, TRANSCRIPT_TAIL_BYTES).expect("tail");
        assert!(tail.len() as u64 <= TRANSCRIPT_TAIL_BYTES);
        assert_eq!(latest_cwd(&tail).as_deref(), Some("/w/feature"));
    }

    #[test]
    fn only_a_regular_file_is_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(read_tail(dir.path(), 1024).is_err());
        assert!(read_tail(&dir.path().join("missing"), 1024).is_err());
    }
}
