//! Bounded JSON diagnostics that Console.app can open directly.

use regex::Regex;
use serde_json::{Map, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const BACKUPS: usize = 3;

static VERBOSE: AtomicBool = AtomicBool::new(false);
static WRITER: OnceLock<Mutex<RollingWriter>> = OnceLock::new();
static URL_PATTERN: OnceLock<Regex> = OnceLock::new();

fn url_pattern() -> &'static Regex {
    URL_PATTERN.get_or_init(|| {
        Regex::new(r#"[a-zA-Z][a-zA-Z0-9+.-]*://[^\s<>"']+"#).expect("valid URL regex")
    })
}

pub fn path(home: &str) -> PathBuf {
    Path::new(home).join("Library/Logs/Finicky/Finicky.log")
}

pub fn setup(home: &str) -> io::Result<()> {
    let log_path = path(home);
    if let Some(parent) = log_path.parent() {
        create_private_dir_all(parent)?;
    }
    let file = open_private_append(&log_path)?;
    let writer = RollingWriter {
        path: log_path,
        file,
    };
    let _ = WRITER.set(Mutex::new(writer));
    Ok(())
}

pub fn set_verbose(verbose: bool) {
    VERBOSE.store(verbose, Ordering::Relaxed);
}

pub fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

pub fn open_private_append(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

pub fn format_rfc3339_utc(time: SystemTime) -> String {
    let dur = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs() as libc::time_t;
    let nanos = dur.subsec_nanos();
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::gmtime_r(&secs, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:09}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        nanos
    )
}

pub fn format_local_hms(time: SystemTime) -> String {
    let dur = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&secs, &mut tm);
    }
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

pub fn redact(value: &str) -> String {
    url_pattern()
        .replace_all(value, |caps: &regex::Captures<'_>| {
            let raw = &caps[0];
            match Url::parse(raw) {
                Ok(parsed) => match parsed.host_str() {
                    Some(host) if !host.is_empty() => {
                        let host = host.trim_start_matches('[').trim_end_matches(']');
                        format!("{}://{}/[omitted]", parsed.scheme(), host)
                    }
                    _ => "[URL omitted]".to_string(),
                },
                Err(_) => "[URL omitted]".to_string(),
            }
        })
        .into_owned()
}

pub fn debug(msg: &str, fields: &[(&str, Value)]) {
    if VERBOSE.load(Ordering::Relaxed) {
        emit("DEBUG", msg, fields);
    }
}

pub fn info(msg: &str, fields: &[(&str, Value)]) {
    emit("INFO", msg, fields);
}

pub fn warn(msg: &str, fields: &[(&str, Value)]) {
    emit("WARN", msg, fields);
}

pub fn error(msg: &str, fields: &[(&str, Value)]) {
    emit("ERROR", msg, fields);
}

fn emit(level: &str, msg: &str, fields: &[(&str, Value)]) {
    let mut obj = Map::new();
    obj.insert(
        "time".to_string(),
        Value::String(format_rfc3339_utc(SystemTime::now())),
    );
    obj.insert("level".to_string(), Value::String(level.to_string()));
    obj.insert("msg".to_string(), Value::String(redact(msg)));
    for (k, v) in fields {
        let sanitized = match *k {
            "url" | "original" | "command" => Value::String("[omitted]".to_string()),
            _ => match v {
                Value::String(s) => Value::String(redact(s)),
                other => other.clone(),
            },
        };
        obj.insert((*k).to_string(), sanitized);
    }
    let mut line = serde_json::to_string(&Value::Object(obj)).unwrap_or_default();
    line.push('\n');
    let bytes = line.as_bytes();
    let _ = io::stderr().write_all(bytes);
    if let Some(writer) = WRITER.get() {
        if let Ok(mut guard) = writer.lock() {
            let _ = guard.write_all(bytes);
        }
    }
}

pub struct RollingWriter {
    pub path: PathBuf,
    pub file: File,
}

impl RollingWriter {
    pub fn write_record(&mut self, data: &[u8]) -> io::Result<usize> {
        let info = self.file.metadata()?;
        if info.len().saturating_add(data.len() as u64) > MAX_BYTES {
            let _ = self.file.flush();
            let last_backup = PathBuf::from(format!("{}.{}", self.path.display(), BACKUPS));
            let _ = fs::remove_file(last_backup);
            for i in (1..BACKUPS).rev() {
                let from = PathBuf::from(format!("{}.{}", self.path.display(), i));
                let to = PathBuf::from(format!("{}.{}", self.path.display(), i + 1));
                let _ = fs::rename(from, to);
            }
            let first_backup = PathBuf::from(format!("{}.1", self.path.display()));
            let _ = fs::rename(&self.path, first_backup);
            self.file = open_private_append(&self.path)?;
        }
        let original = data.len();
        if data.len() as u64 > MAX_BYTES {
            let limit = (MAX_BYTES as usize).saturating_sub(32);
            let prefix = String::from_utf8_lossy(&data[..limit]);
            let mut truncated = prefix.trim().as_bytes().to_vec();
            truncated.extend_from_slice(b" [truncated]\n");
            self.file.write_all(&truncated)?;
        } else {
            self.file.write_all(data)?;
        }
        Ok(original)
    }
}

impl Write for RollingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_record(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("finicky-{prefix}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_diagnostics_omit_url_credentials_paths_and_queries() {
        let cases = [
            (
                "failed https://user:password@example.com/private?token=TEST_SECRET#fragment",
                "failed https://example.com/[omitted]",
            ),
            (
                "open slack://channel?token=TEST_SECRET",
                "open slack://channel/[omitted]",
            ),
            ("rule gov: missing field", "rule gov: missing field"),
        ];
        for (input, want) in cases {
            assert_eq!(redact(input), want, "input={input:?}");
        }
    }

    #[test]
    fn test_diagnostic_log_rotation_is_bounded() {
        let dir = temp_dir("logger-rot");
        let log_path = dir.join("Finicky.log");
        let file = open_private_append(&log_path).unwrap();
        let mut w = RollingWriter {
            path: log_path.clone(),
            file,
        };
        let record = vec![b'x'; (MAX_BYTES / 2) as usize];
        for _ in 0..20 {
            w.write_record(&record).unwrap();
        }
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().map(Result::unwrap).collect();
        assert_eq!(entries.len(), BACKUPS + 1);
        for entry in entries {
            let len = entry.metadata().unwrap().len();
            assert!(
                len <= MAX_BYTES,
                "{:?} exceeds size limit",
                entry.file_name()
            );
        }
        let oversized = vec![b'x'; (MAX_BYTES as usize) + 100];
        w.write_record(&oversized).unwrap();
        let len = fs::metadata(&log_path).unwrap().len();
        assert!(len <= MAX_BYTES, "oversized record defeated bound");

        let _ = fs::remove_dir_all(&dir);
    }
}
