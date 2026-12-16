//! Bounded local timing metadata without URL paths or error text.

use crate::logger::{create_private_dir_all, format_rfc3339_utc, open_private_append};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const BACKUPS: usize = 4;

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Event {
    #[serde(
        rename = "opener_app",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub opener: String,
    #[serde(rename = "time")]
    pub time: String,
    #[serde(rename = "session")]
    pub session: String,
    #[serde(rename = "event")]
    pub kind: String,
    #[serde(rename = "request_id", default, skip_serializing_if = "is_zero_u64")]
    pub id: u64,
    #[serde(rename = "hostname", default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(rename = "app", default, skip_serializing_if = "String::is_empty")]
    pub app: String,
    #[serde(rename = "profile", default, skip_serializing_if = "String::is_empty")]
    pub profile: String,
    #[serde(
        rename = "foreground_app",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub foreground: String,
    #[serde(rename = "duration_ms", default, skip_serializing_if = "is_zero_f64")]
    pub duration_ms: f64,
    #[serde(
        rename = "since_receipt_ms",
        default,
        skip_serializing_if = "is_zero_f64"
    )]
    pub since_receipt_ms: f64,
    #[serde(
        rename = "previous_receipt_ms",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub idle_ms: Option<f64>,
    #[serde(
        rename = "error_class",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub error: String,
    #[serde(rename = "background", default, skip_serializing_if = "is_false")]
    pub background: bool,
    #[serde(rename = "dry_run", default, skip_serializing_if = "is_false")]
    pub dry_run: bool,
    #[serde(
        rename = "dropped_events",
        default,
        skip_serializing_if = "is_zero_u64"
    )]
    pub dropped: u64,
}

pub struct Recorder {
    sender: Mutex<Option<SyncSender<Event>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    session: String,
    seq: AtomicU64,
    previous_ns: AtomicI64,
    observe_until_ns: AtomicI64,
    dropped: Arc<AtomicU64>,
    foreground: RwLock<String>,
}

pub struct Trace {
    recorder: Arc<Recorder>,
    pub id: u64,
    pub received: Instant,
}

fn now_unix_nanos(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(i64::MAX as u128) as i64
}

pub fn host(raw: &str) -> String {
    if !has_valid_percent_escapes(raw) {
        return String::new();
    }
    let parsed = match Url::parse(raw) {
        Ok(u) => u,
        Err(_) => return String::new(),
    };
    let Some(h) = parsed.host_str() else {
        return String::new();
    };
    let h = h.trim_start_matches('[').trim_end_matches(']');
    if h.is_empty() || h.len() > 253 {
        return String::new();
    }
    h.to_ascii_lowercase()
}

fn has_valid_percent_escapes(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

pub fn label(s: &str) -> String {
    if s.len() > 128 {
        return "redacted".to_string();
    }
    for c in s.chars() {
        if !(c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')')) {
            return "redacted".to_string();
        }
    }
    s.to_string()
}

impl Recorder {
    pub fn new(dir: PathBuf) -> Arc<Self> {
        let (tx, rx) = mpsc::sync_channel::<Event>(256);
        let dropped = Arc::new(AtomicU64::new(0));
        let worker_dropped = Arc::clone(&dropped);
        let session = format!(
            "{}-{}",
            now_unix_nanos(SystemTime::now()),
            std::process::id()
        );
        let handle = thread::spawn(move || {
            writer_loop(&dir, rx, worker_dropped);
        });
        Arc::new(Self {
            sender: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(handle)),
            session,
            seq: AtomicU64::new(0),
            previous_ns: AtomicI64::new(0),
            observe_until_ns: AtomicI64::new(0),
            dropped,
            foreground: RwLock::new(String::new()),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_capacity_for_test(capacity: usize) -> (Arc<Self>, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::sync_channel::<Event>(capacity);
        let recorder = Arc::new(Self {
            sender: Mutex::new(Some(tx)),
            worker: Mutex::new(None),
            session: format!(
                "{}-{}",
                now_unix_nanos(SystemTime::now()),
                std::process::id()
            ),
            seq: AtomicU64::new(0),
            previous_ns: AtomicI64::new(0),
            observe_until_ns: AtomicI64::new(0),
            dropped: Arc::new(AtomicU64::new(0)),
            foreground: RwLock::new(String::new()),
        });
        (recorder, rx)
    }

    pub fn record(&self, mut e: Event) {
        if e.time.is_empty() {
            e.time = format_rfc3339_utc(SystemTime::now());
        }
        e.session = self.session.clone();
        e.app = label(&e.app);
        e.profile = label(&e.profile);
        e.foreground = label(&e.foreground);
        e.opener = label(&e.opener);

        let guard = match self.sender.lock() {
            Ok(g) => g,
            Err(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return;
            }
        };
        let Some(tx) = guard.as_ref() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        match tx.try_send(e) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn foreground(&self, app: &str) {
        let sanitized = label(app);
        if let Ok(mut guard) = self.foreground.write() {
            *guard = sanitized;
        }
        let now = SystemTime::now();
        if now_unix_nanos(now) <= self.observe_until_ns.load(Ordering::Relaxed) {
            // Foreground events have no request ID: overlapping opens prevent causal attribution.
            self.record(Event {
                time: format_rfc3339_utc(now),
                kind: "foreground_observed".to_string(),
                app: app.to_string(),
                ..Default::default()
            });
        }
    }

    pub fn begin(
        self: &Arc<Self>,
        raw: &str,
        received_wall: SystemTime,
        received_mono: Instant,
        opener: &str,
    ) -> Trace {
        let id = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let received_ns = now_unix_nanos(received_wall);
        let prior = self.previous_ns.swap(received_ns, Ordering::Relaxed);
        let idle_ms = if prior != 0 {
            Some((received_ns - prior) as f64 / 1e6)
        } else {
            None
        };
        let fg = self
            .foreground
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let until_ns = received_ns.saturating_add(15_000_000_000);
        self.observe_until_ns.store(until_ns, Ordering::Relaxed);

        self.record(Event {
            time: format_rfc3339_utc(received_wall),
            kind: "received".to_string(),
            id,
            host: host(raw),
            opener: opener.to_string(),
            foreground: fg,
            idle_ms,
            ..Default::default()
        });
        Trace {
            recorder: Arc::clone(self),
            id,
            received: received_mono,
        }
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.sender.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn clear_observe_until(&self) {
        self.observe_until_ns.store(0, Ordering::Relaxed);
    }
}

impl Trace {
    pub fn record(&self, mut e: Event) {
        let now_wall = SystemTime::now();
        let elapsed_ms = self.received.elapsed().as_secs_f64() * 1000.0;
        e.time = format_rfc3339_utc(now_wall);
        e.id = self.id;
        e.since_receipt_ms = elapsed_ms;
        self.recorder.record(e);
    }

    pub fn stage(&self, kind: &str, start: Instant, failed: bool) {
        let mut e = Event {
            kind: kind.to_string(),
            duration_ms: start.elapsed().as_secs_f64() * 1000.0,
            ..Default::default()
        };
        if failed {
            e.error = format!("{kind}_failed");
        }
        self.record(e);
    }
}

pub fn record_stage(trace: Option<&Trace>, kind: &str, start: Instant, failed: bool) {
    if let Some(t) = trace {
        t.stage(kind, start, failed);
    }
}

pub fn record_event(trace: Option<&Trace>, e: Event) {
    if let Some(t) = trace {
        t.record(e);
    }
}

fn writer_loop(dir: &Path, rx: mpsc::Receiver<Event>, dropped: Arc<AtomicU64>) {
    let mut file: Option<File> = None;
    let mut size: u64 = 0;
    let path = dir.join("events.jsonl");

    while let Ok(mut e) = rx.recv() {
        e.dropped = dropped.swap(0, Ordering::Relaxed);
        let mut data = match serde_json::to_vec(&e) {
            Ok(d) => d,
            Err(_) => {
                dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                continue;
            }
        };
        data.push(b'\n');

        if file.is_some() && size.saturating_add(data.len() as u64) > MAX_BYTES {
            file = None;
            // Rotation and disk errors never block the URL handler.
            for i in (1..BACKUPS).rev() {
                let from = PathBuf::from(format!("{}.{}", path.display(), i));
                let to = PathBuf::from(format!("{}.{}", path.display(), i + 1));
                if let Err(err) = fs::rename(&from, &to) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        break;
                    }
                }
            }
            let first = PathBuf::from(format!("{}.1", path.display()));
            if fs::rename(&path, &first).is_err() {
                dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                continue;
            }
        }

        if file.is_none() {
            if create_private_dir_all(dir).is_err() {
                dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                continue;
            }
            let opened = match open_private_append(&path) {
                Ok(f) => f,
                Err(_) => {
                    dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                    continue;
                }
            };
            if fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).is_err() {
                dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                continue;
            }
            let meta = match opened.metadata() {
                Ok(m) => m,
                Err(_) => {
                    dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                    continue;
                }
            };
            size = meta.len();
            file = Some(opened);
            if size.saturating_add(data.len() as u64) > MAX_BYTES {
                // Requeue is unnecessary; the next event rotates an existing full file.
                dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                continue;
            }
        }

        if let Some(ref mut f) = file {
            match f.write(&data) {
                Ok(n) => {
                    size = size.saturating_add(n as u64);
                    if n != data.len() {
                        file = None;
                        dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                    }
                }
                Err(_) => {
                    file = None;
                    dropped.fetch_add(e.dropped + 1, Ordering::Relaxed);
                }
            }
        }
    }
    let _ = Duration::from_millis(0);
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
    fn test_privacy_and_stages() {
        let dir = temp_dir("timing-privacy");
        let r = Recorder::new(dir.clone());
        let trace = r.begin(
            "https://user:SECRET@example.com/private/TOKEN?auth=SECRET#SECRET",
            SystemTime::now(),
            Instant::now(),
            "com.example.sender",
        );
        trace.record(Event {
            kind: "dispatch_started".to_string(),
            app: "https://SECRET/".to_string(),
            profile: "SECRET?token=value".to_string(),
            ..Default::default()
        });
        trace.stage("resolution", Instant::now(), true);
        r.begin(
            "https://example.net",
            SystemTime::now(),
            Instant::now(),
            "com.example.sender",
        );
        r.close();

        let events_path = dir.join("events.jsonl");
        let data = fs::read_to_string(&events_path).unwrap();
        for secret in ["SECRET", "TOKEN", "private", "auth", "user:"] {
            assert!(
                !data.contains(secret),
                "sensitive value {secret:?} persisted"
            );
        }
        assert!(data.contains("example.com") && data.contains("previous_receipt_ms"));
        for line in data.trim().lines() {
            let e: Event = serde_json::from_str(line).unwrap();
            assert!(!e.session.is_empty() && !e.time.is_empty());
        }
        let mode = fs::metadata(&events_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "metrics are not private");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_queue_does_not_block() {
        let (r, _rx) = Recorder::with_capacity_for_test(1);
        for _ in 0..10_000 {
            r.record(Event {
                kind: "test".to_string(),
                ..Default::default()
            });
        }
        assert_eq!(r.dropped_count(), 9999);
    }

    #[test]
    fn test_rotation() {
        let dir = temp_dir("timing-rot");
        let path = dir.join("events.jsonl");
        for _ in 0..(BACKUPS + 2) {
            fs::write(&path, "x".repeat(MAX_BYTES as usize)).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            let r = Recorder::new(dir.clone());
            r.record(Event {
                kind: "first".to_string(),
                ..Default::default()
            });
            r.record(Event {
                kind: "second".to_string(),
                ..Default::default()
            });
            r.close();
        }
        let files: Vec<_> = fs::read_dir(&dir).unwrap().map(Result::unwrap).collect();
        assert_eq!(files.len(), BACKUPS + 1);
        for f in files {
            assert!(f.metadata().unwrap().len() <= MAX_BYTES);
        }
        let data = fs::read_to_string(&path).unwrap();
        assert!(data.contains("dropped_events"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_foreground_window_and_none_trace() {
        record_stage(None, "test", Instant::now(), false);
        let dir = temp_dir("timing-fg");
        let r = Recorder::new(dir.clone());
        r.foreground("before");
        r.begin(
            "file:///private/SECRET",
            SystemTime::now(),
            Instant::now(),
            "com.example.sender",
        );
        r.foreground("during");
        r.clear_observe_until();
        r.foreground("after");
        r.close();
        let data = fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert_eq!(data.matches("foreground_observed").count(), 1, "{data}");
        assert!(!data.contains("SECRET"), "{data}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_invalid_url_does_not_leak() {
        for raw in [
            "https://example.com/%SECRET",
            "file:///SECRET",
            "spotify:SECRET",
            "https://user:SECRET@/path",
        ] {
            let h = host(raw);
            assert!(h.is_empty(), "raw={raw:?} produced unexpected host {h:?}");
        }
    }

    #[test]
    fn test_concurrent_producers() {
        let dir = temp_dir("timing-conc");
        let r = Recorder::new(dir.clone());
        let mut handles = Vec::new();
        for _ in 0..8 {
            let r = Arc::clone(&r);
            handles.push(thread::spawn(move || {
                for _ in 0..1000 {
                    let trace = r.begin(
                        "https://example.com",
                        SystemTime::now(),
                        Instant::now(),
                        "com.example.sender",
                    );
                    r.foreground("org.mozilla.firefox");
                    trace.stage("dispatch_completed", Instant::now(), false);
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        r.close();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_disk_failure_does_not_block() {
        let dir = temp_dir("timing-disk");
        let blocking_file = dir.join("file");
        fs::write(&blocking_file, b"").unwrap();
        let r = Recorder::new(blocking_file.join("impossible"));
        for _ in 0..1000 {
            r.record(Event {
                kind: "test".to_string(),
                ..Default::default()
            });
        }
        r.close();
        assert_eq!(r.dropped_count(), 1000);
        let _ = fs::remove_dir_all(&dir);
    }
}
