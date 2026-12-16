//! Chromium internal singleton socket handoff to a running Google Chrome process.

use crate::browser::BrowserConfig;
use crate::chrome_identity::{chrome_peer_pid, verify_chrome_signature};
use crate::timing::{self, Event, Trace};
use std::fs::{self, Metadata};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const CHROME_EXECUTABLE: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffResult {
    pub status: &'static str,
    pub reason: &'static str,
}

impl HandoffResult {
    pub fn not_sent(reason: &'static str) -> Self {
        Self {
            status: "not_sent",
            reason,
        }
    }

    pub fn may_fallback(&self) -> bool {
        self.status == "not_sent" || self.status == "rejected"
    }
}

pub fn handoff_eligible(
    config: &BrowserConfig,
    profile: &str,
    background: bool,
    dry_run: bool,
) -> bool {
    let env_val = std::env::var("FINICKY_CHROME_HANDOFF").ok();
    handoff_eligible_with_env(config, profile, background, dry_run, env_val.as_deref())
}

pub fn handoff_eligible_with_env(
    config: &BrowserConfig,
    profile: &str,
    background: bool,
    dry_run: bool,
    env_val: Option<&str>,
) -> bool {
    !dry_run
        && !background
        && config.args.is_empty()
        && (config.name == "Google Chrome" || config.name == "com.google.Chrome")
        && profile.starts_with("--profile-directory=")
        && env_val != Some("0")
}

/// Chromium's internal singleton protocol forwards the profile and URL to running Chrome.
/// A write without an acknowledgement has an unknown outcome and must never be retried.
pub fn try_chrome_handoff(
    home: Option<&str>,
    profile: &str,
    url: &str,
    trace: Option<&Trace>,
) -> HandoffResult {
    let start = Instant::now();
    let result = match home {
        Some(home_dir) if !home_dir.is_empty() => {
            let root = Path::new(home_dir).join("Library/Application Support/Google/Chrome");
            let profile_dir = profile
                .strip_prefix("--profile-directory=")
                .unwrap_or(profile);
            send_chrome_handoff(
                &root,
                profile_dir,
                url,
                Duration::from_secs(2),
                verify_chrome_signature,
            )
        }
        _ => HandoffResult::not_sent("home_unavailable"),
    };
    timing::record_stage(trace, "chrome_handoff", start, result.status == "unknown");
    timing::record_event(
        trace,
        Event {
            kind: format!("chrome_handoff_{}", result.status),
            ..Default::default()
        },
    );
    if result.may_fallback() {
        timing::record_event(
            trace,
            Event {
                kind: format!("chrome_handoff_fallback_{}", result.reason),
                ..Default::default()
            },
        );
    }
    result
}

#[derive(Clone, Copy)]
enum PathKind {
    Dir,
    Symlink,
    Socket,
}

fn owned_chrome_path(path: &Path, kind: PathKind) -> io::Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    let euid = unsafe { libc::geteuid() };
    let ft = meta.file_type();
    let matches_kind = match kind {
        PathKind::Dir => ft.is_dir(),
        PathKind::Symlink => ft.is_symlink(),
        PathKind::Socket => ft.is_socket(),
    };
    if meta.uid() != euid || !matches_kind {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected owner or type",
        ));
    }
    Ok(meta)
}

fn chrome_link(path: &Path) -> io::Result<String> {
    owned_chrome_path(path, PathKind::Symlink)?;
    let target = fs::read_link(path)?;
    let value = target
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 link"))?
        .to_string();
    if value.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty link"));
    }
    Ok(value)
}

pub fn local_hostname() -> io::Result<String> {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8(buf[..len].to_vec())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn send_chrome_handoff<F>(
    root: &Path,
    profile: &str,
    url: &str,
    timeout: Duration,
    mut verify: F,
) -> HandoffResult
where
    F: FnMut(i32, Duration) -> bool,
{
    if profile.is_empty()
        || profile == "."
        || profile == ".."
        || profile.contains('/')
        || profile.contains('\\')
    {
        return HandoffResult::not_sent("invalid_message");
    }

    let cwd = match std::env::current_dir()
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
    {
        Some(c) => c,
        None => return HandoffResult::not_sent("cwd_unavailable"),
    };

    let profile_arg = format!("--profile-directory={profile}");
    let parts = [
        "START",
        cwd.as_str(),
        CHROME_EXECUTABLE,
        profile_arg.as_str(),
        url,
    ];
    for part in parts {
        if part.contains('\0') || part != part.trim() {
            return HandoffResult::not_sent("invalid_message");
        }
    }
    let message = parts.join("\0");
    if url.is_empty() || message.len() >= 32_768 {
        return HandoffResult::not_sent("invalid_message");
    }

    let root = match fs::canonicalize(root) {
        Ok(p) => p,
        Err(_) => return HandoffResult::not_sent("session_unavailable"),
    };
    let root_meta = match owned_chrome_path(&root, PathKind::Dir) {
        Ok(m) => m,
        Err(_) => return HandoffResult::not_sent("unsafe_directory"),
    };
    if root_meta.mode() & 0o022 != 0 {
        return HandoffResult::not_sent("unsafe_directory");
    }

    let target_str = match chrome_link(&root.join("SingletonSocket")) {
        Ok(t) => t,
        Err(_) => return HandoffResult::not_sent("session_unavailable"),
    };
    let target = PathBuf::from(&target_str);
    if !target.is_absolute() || target_str.len() >= 104 {
        return HandoffResult::not_sent("unsupported_socket");
    }

    let Some(parent) = target.parent() else {
        return HandoffResult::not_sent("unsafe_directory");
    };
    let parent_meta = match owned_chrome_path(parent, PathKind::Dir) {
        Ok(m) => m,
        Err(_) => return HandoffResult::not_sent("unsafe_directory"),
    };
    if parent_meta.mode() & 0o077 != 0 {
        return HandoffResult::not_sent("unsafe_directory");
    }

    if owned_chrome_path(&target, PathKind::Socket).is_err() {
        return HandoffResult::not_sent("session_unavailable");
    }

    let cookie = match chrome_link(&root.join("SingletonCookie")) {
        Ok(c) => c,
        Err(_) => return HandoffResult::not_sent("session_unavailable"),
    };
    let lock = match chrome_link(&root.join("SingletonLock")) {
        Ok(l) => l,
        Err(_) => return HandoffResult::not_sent("session_unavailable"),
    };

    let Some(sep) = lock.rfind('-') else {
        return HandoffResult::not_sent("invalid_lock");
    };
    let hostname = match local_hostname() {
        Ok(h) => h,
        Err(_) => return HandoffResult::not_sent("invalid_lock"),
    };
    if sep < 1 || lock[..sep] != hostname {
        return HandoffResult::not_sent("invalid_lock");
    }
    let pid: i32 = match lock[sep + 1..].parse() {
        Ok(p) if p > 0 => p,
        _ => return HandoffResult::not_sent("invalid_lock"),
    };

    let check_session = || -> bool {
        let checks = [
            (root.join("SingletonCookie"), cookie.as_str()),
            (parent.join("SingletonCookie"), cookie.as_str()),
            (root.join("SingletonSocket"), target_str.as_str()),
            (root.join("SingletonLock"), lock.as_str()),
        ];
        for (path, expected) in checks {
            match chrome_link(&path) {
                Ok(actual) if actual == expected => {}
                _ => return false,
            }
        }
        true
    };

    if !check_session() {
        return HandoffResult::not_sent("session_changed");
    }

    let deadline = Instant::now() + timeout;
    let mut conn = match connect_unix_with_deadline(&target, deadline) {
        Ok(c) => c,
        Err(_) => return HandoffResult::not_sent("connect_failed"),
    };

    if chrome_peer_pid(conn.as_raw_fd()) != pid {
        return HandoffResult::not_sent("peer_mismatch");
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if !verify(pid, remaining) {
        return HandoffResult::not_sent("identity_unverified");
    }

    if !check_session() {
        return HandoffResult::not_sent("session_changed");
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return HandoffResult::not_sent("deadline_expired");
    }
    if conn.set_write_timeout(Some(remaining)).is_err()
        || conn.set_read_timeout(Some(remaining)).is_err()
    {
        return HandoffResult::not_sent("deadline_failed");
    }

    // Any write attempt can leave a partial message. Do not fall back afterward.
    if conn.write_all(message.as_bytes()).is_err() {
        return HandoffResult {
            status: "unknown",
            reason: "write_failed",
        };
    }
    if conn.shutdown(Shutdown::Write).is_err() {
        return HandoffResult {
            status: "unknown",
            reason: "shutdown_failed",
        };
    }

    let mut reply = Vec::with_capacity(9);
    let mut buf = [0u8; 9];
    while reply.len() < 9 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return HandoffResult {
                status: "unknown",
                reason: "ack_failed",
            };
        }
        // Best-effort tighten read timeout; ignore errors if the peer already closed after writing.
        let _ = conn.set_read_timeout(Some(remaining));
        let max_read = 9 - reply.len();
        match conn.read(&mut buf[..max_read]) {
            Ok(0) => break,
            Ok(n) => reply.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                return HandoffResult {
                    status: "unknown",
                    reason: "ack_failed",
                };
            }
        }
    }

    match reply.as_slice() {
        b"ACK" => HandoffResult {
            status: "acknowledged",
            reason: "",
        },
        b"SHUTDOWN" => HandoffResult {
            status: "rejected",
            reason: "browser_shutdown",
        },
        _ => HandoffResult {
            status: "unknown",
            reason: "unexpected_reply",
        },
    }
}

fn connect_unix_with_deadline(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    if deadline.saturating_duration_since(Instant::now()).is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "connect deadline expired",
        ));
    }

    let path_bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.is_empty() || path_bytes.len() >= addr.sun_path.len() || path_bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid unix socket path",
        ));
    }

    let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + path_bytes.len() + 1)
        as libc::socklen_t;
    addr.sun_len = addr_len as u8;
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(path_bytes.iter()) {
        *dst = src as libc::c_char;
    }

    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // Wrap immediately so every error path closes the file descriptor.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };

    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let nosigpipe: libc::c_int = 1;
    let _ = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&raw const nosigpipe).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    stream.set_nonblocking(true)?;

    loop {
        let rc = unsafe { libc::connect(fd, (&raw const addr).cast::<libc::sockaddr>(), addr_len) };
        if rc == 0 {
            break;
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EAGAIN) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "connect timed out"));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(5)));
                continue;
            }
            Some(libc::EINPROGRESS) => {
                loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "connect timed out"));
                    }
                    let timeout_ms =
                        remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let poll_rc = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
                    if poll_rc < 0 {
                        let poll_err = io::Error::last_os_error();
                        if poll_err.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(poll_err);
                    }
                    if poll_rc == 0 {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "connect timed out"));
                    }
                    let mut so_err: libc::c_int = 0;
                    let mut so_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                    if unsafe {
                        libc::getsockopt(
                            fd,
                            libc::SOL_SOCKET,
                            libc::SO_ERROR,
                            (&raw mut so_err).cast(),
                            &raw mut so_len,
                        )
                    } < 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                    if so_err != 0 {
                        return Err(io::Error::from_raw_os_error(so_err));
                    }
                    break;
                }
                break;
            }
            _ => return Err(err),
        }
    }

    stream.set_nonblocking(false)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome_identity::verify_chrome_signature;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::thread;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct MockChrome {
        root: PathBuf,
        parent: PathBuf,
        listener: Option<UnixListener>,
    }

    impl MockChrome {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let root = PathBuf::from(format!(
                "/private/tmp/finicky-ho-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();

            let parent = root.join("s");
            fs::create_dir(&parent).unwrap();
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();

            let target = parent.join("SingletonSocket");
            let listener = UnixListener::bind(&target).unwrap();
            let host = local_hostname().unwrap();
            let pid = std::process::id();

            let links = [
                (
                    root.join("SingletonSocket"),
                    target.to_str().unwrap().to_string(),
                ),
                (root.join("SingletonCookie"), "test-cookie".to_string()),
                (parent.join("SingletonCookie"), "test-cookie".to_string()),
                (root.join("SingletonLock"), format!("{host}-{pid}")),
            ];
            for (path, value) in links {
                symlink(value, path).unwrap();
            }

            Self {
                root,
                parent,
                listener: Some(listener),
            }
        }

        fn serve(
            &mut self,
            reply: &'static str,
            delay: Duration,
        ) -> (mpsc::Receiver<String>, thread::JoinHandle<()>) {
            let listener = self.listener.take().unwrap();
            let (tx, rx) = mpsc::channel();
            let handle = thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut buf = Vec::new();
                    let _ = stream.read_to_end(&mut buf);
                    let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                    for &b in reply.as_bytes() {
                        let _ = stream.write_all(&[b]);
                    }
                }
            });
            (rx, handle)
        }
    }

    impl Drop for MockChrome {
        fn drop(&mut self) {
            self.listener.take();
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn allow_mock_chrome(pid: i32, _timeout: Duration) -> bool {
        pid == std::process::id() as i32
    }

    #[test]
    fn test_chrome_handoff_protocol() {
        struct Case {
            name: &'static str,
            reply: &'static str,
            status: &'static str,
            delay: Duration,
        }
        let cases = [
            Case {
                name: "ack",
                reply: "ACK",
                status: "acknowledged",
                delay: Duration::ZERO,
            },
            Case {
                name: "shutdown",
                reply: "SHUTDOWN",
                status: "rejected",
                delay: Duration::ZERO,
            },
            Case {
                name: "unexpected",
                reply: "WRONG",
                status: "unknown",
                delay: Duration::ZERO,
            },
            Case {
                name: "empty",
                reply: "",
                status: "unknown",
                delay: Duration::ZERO,
            },
            Case {
                name: "timeout",
                reply: "ACK",
                status: "unknown",
                delay: Duration::from_millis(120),
            },
        ];
        for tc in cases {
            let mut mock = MockChrome::new();
            let (rx, handle) = mock.serve(tc.reply, tc.delay);
            let url = "https://example.com/path?token=TEST_SECRET";
            let result = send_chrome_handoff(
                &mock.root,
                "Profile 1",
                url,
                Duration::from_millis(75),
                allow_mock_chrome,
            );
            assert_eq!(result.status, tc.status, "case {}: got {result:?}", tc.name);
            let cwd = std::env::current_dir().unwrap();
            let want = [
                "START",
                cwd.to_str().unwrap(),
                CHROME_EXECUTABLE,
                "--profile-directory=Profile 1",
                url,
            ]
            .join("\0");
            let got = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(got, want, "case {}: profile or URL changed", tc.name);
            if result.status == "unknown" {
                assert!(
                    !result.may_fallback(),
                    "case {}: uncertain delivery must not retry",
                    tc.name
                );
            }
            let _ = handle.join();
        }
    }

    #[test]
    fn test_chrome_handoff_rejects_before_sending() {
        let change_link = |path: PathBuf, value: &str| {
            fs::remove_file(&path).unwrap();
            symlink(value, &path).unwrap();
        };
        for name in ["cookie", "identity", "peer", "permissions", "race"] {
            let mut mock = MockChrome::new();
            let mut connects = false;
            match name {
                "cookie" => {
                    change_link(mock.parent.join("SingletonCookie"), "wrong");
                }
                "identity" => {
                    connects = true;
                }
                "peer" => {
                    connects = true;
                    let host = local_hostname().unwrap();
                    change_link(mock.root.join("SingletonLock"), &format!("{host}-99999999"));
                }
                "permissions" => {
                    fs::set_permissions(&mock.parent, fs::Permissions::from_mode(0o755)).unwrap();
                }
                "race" => {
                    connects = true;
                }
                _ => unreachable!(),
            }
            let server = if connects {
                Some(mock.serve("", Duration::ZERO))
            } else {
                None
            };
            let parent_cookie = mock.parent.join("SingletonCookie");
            let result = send_chrome_handoff(
                &mock.root,
                "Default",
                "https://example.com",
                Duration::from_secs(1),
                |pid, timeout| match name {
                    "identity" => false,
                    "race" => {
                        change_link(parent_cookie.clone(), "changed");
                        true
                    }
                    _ => allow_mock_chrome(pid, timeout),
                },
            );
            assert_eq!(result.status, "not_sent", "case {name}: got {result:?}");
            assert!(result.may_fallback(), "case {name}: should allow fallback");
            if let Some((rx, handle)) = server {
                let got = rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(
                    got.is_empty(),
                    "case {name}: message sent to unverified session"
                );
                let _ = handle.join();
            }
        }
    }

    #[test]
    fn test_chrome_handoff_missing_session_and_invalid_message() {
        let missing = Path::new("/no-such-finicky-test-profile");
        let res = send_chrome_handoff(
            missing,
            "Default",
            "https://example.com",
            Duration::from_secs(1),
            allow_mock_chrome,
        );
        assert_eq!(res.status, "not_sent");
        assert!(res.may_fallback());

        let long_url = "x".repeat(32_768);
        let cases = [
            ("../Default", "https://example.com"),
            ("Default", "x\0--incognito"),
            ("Default", long_url.as_str()),
            ("Default", " https://example.com"),
            ("", "https://example.com"),
        ];
        for (profile, url) in cases {
            let res = send_chrome_handoff(
                missing,
                profile,
                url,
                Duration::from_secs(1),
                allow_mock_chrome,
            );
            assert_eq!(res.status, "not_sent", "profile={profile:?}");
            assert_eq!(res.reason, "invalid_message", "profile={profile:?}");
        }
    }

    #[test]
    fn test_chrome_handoff_eligibility() {
        struct Case {
            name: &'static str,
            args: Vec<String>,
            background: bool,
            dry_run: bool,
            want: bool,
        }
        let cases = [
            Case {
                name: "Google Chrome",
                args: vec![],
                background: false,
                dry_run: false,
                want: true,
            },
            Case {
                name: "com.google.Chrome",
                args: vec![],
                background: false,
                dry_run: false,
                want: true,
            },
            Case {
                name: "Google Chrome",
                args: vec![],
                background: true,
                dry_run: false,
                want: false,
            },
            Case {
                name: "Google Chrome",
                args: vec![],
                background: false,
                dry_run: true,
                want: false,
            },
            Case {
                name: "Google Chrome",
                args: vec!["--incognito".to_string()],
                background: false,
                dry_run: false,
                want: false,
            },
            Case {
                name: "Firefox",
                args: vec![],
                background: false,
                dry_run: false,
                want: false,
            },
        ];
        for tc in cases {
            let cfg = BrowserConfig {
                name: tc.name.to_string(),
                args: tc.args.clone(),
                ..Default::default()
            };
            assert_eq!(
                handoff_eligible_with_env(
                    &cfg,
                    "--profile-directory=Default",
                    tc.background,
                    tc.dry_run,
                    Some("1")
                ),
                tc.want,
                "eligibility differs for {}",
                tc.name
            );
        }
        let chrome = BrowserConfig {
            name: "Google Chrome".to_string(),
            ..Default::default()
        };
        assert!(!handoff_eligible_with_env(
            &chrome,
            "",
            false,
            false,
            Some("1")
        ));
        assert!(!handoff_eligible_with_env(
            &chrome,
            "--profile-directory=Default",
            false,
            false,
            Some("0")
        ));
    }

    #[test]
    fn test_chrome_handoff_connect_timeout_allows_fallback() {
        // Case 1: an exhausted handoff budget aborts before connecting and allows fallback.
        let mock = MockChrome::new();
        let res = send_chrome_handoff(
            &mock.root,
            "Default",
            "https://example.com",
            Duration::ZERO,
            allow_mock_chrome,
        );
        assert_eq!(res.status, "not_sent");
        assert_eq!(res.reason, "connect_failed");
        assert!(res.may_fallback());

        // Case 2: a listening socket with a full backlog (no accept) bounds connect within budget.
        let mock_full = MockChrome::new();
        let target = mock_full.parent.join("SingletonSocket");
        let mut fillers = Vec::new();
        for _ in 0..256 {
            match connect_unix_with_deadline(&target, Instant::now() + Duration::from_millis(5)) {
                Ok(s) => fillers.push(s),
                Err(_) => break,
            }
        }
        let start = Instant::now();
        let res = send_chrome_handoff(
            &mock_full.root,
            "Default",
            "https://example.com",
            Duration::from_millis(40),
            allow_mock_chrome,
        );
        let elapsed = start.elapsed();
        assert_eq!(res.status, "not_sent", "got {res:?}");
        assert_eq!(res.reason, "connect_failed", "got {res:?}");
        assert!(res.may_fallback());
        assert!(
            elapsed < Duration::from_secs(1),
            "connect exceeded handoff budget: {elapsed:?}"
        );
        drop(fillers);
    }

    #[test]
    fn test_chrome_signature_rejects_test_process() {
        assert!(!verify_chrome_signature(
            std::process::id() as i32,
            Duration::from_secs(1)
        ));
    }
}
