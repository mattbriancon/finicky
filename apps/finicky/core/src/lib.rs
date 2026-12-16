//! Finicky Rust core exposed to the Swift macOS shell via UniFFI.

pub mod browser;
pub mod chrome_handoff;
pub mod chrome_identity;
pub mod config;
pub mod logger;
pub mod shorturl;
pub mod store;
pub mod timing;

use base64::Engine as _;
use browser::BrowserConfig;
use config::{Config, Decision, Opener};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use store::Store;
use timing::{Event, Recorder, Trace};

uniffi::setup_scaffolding!();

const BUNDLE_ID: &str = "se.johnste.finicky";
const REVISION: &str = env!("FINICKY_REVISION");
const BUILD_DATE: &str = env!("FINICKY_BUILD_DATE");

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct ModifierKeys {
    pub shift: bool,
    pub option: bool,
    pub command: bool,
    pub control: bool,
    pub caps_lock: bool,
    pub fn_key: bool,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct UrlOpener {
    pub name: Option<String>,
    pub bundle_id: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct LaunchConfig {
    pub should_run_app: bool,
    pub exit_code: i32,
    pub open_menu: bool,
    pub show_status_item: bool,
    pub keep_running: bool,
}

#[uniffi::export(callback_interface)]
pub trait HostBridge: Send + Sync {
    fn set_status(&self, path: String, message: String, log_path: String, failed: bool);
    fn get_modifier_keys(&self) -> ModifierKeys;
    fn get_home_directory(&self) -> Option<String>;
    fn get_default_handler(&self, scheme: String) -> Option<String>;
    fn set_default_handler(&self, bundle_id: String, scheme: String) -> bool;
}

struct UrlInfo {
    trace: Option<Trace>,
    url: String,
    opener: Opener,
    open_in_background: bool,
}

enum AppMessage {
    Url(UrlInfo),
    MenuOpened,
    ReloadRequested,
}

struct Runtime {
    tx: Sender<AppMessage>,
    metrics: Arc<Recorder>,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

#[derive(Debug, Default)]
struct CliOptions {
    config: String,
    open_menu: bool,
    dry_run: bool,
    check_config: bool,
    explain: String,
}

fn parse_cli_args(args: &[String]) -> Result<CliOptions, (i32, String)> {
    let mut opts = CliOptions::default();
    let mut i = if args.is_empty() { 0 } else { 1 };
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        let stripped = arg.strip_prefix("--").unwrap_or(&arg[1..]);
        let (name, inline_val) = match stripped.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (stripped, None),
        };
        match name {
            "h" | "help" => {
                let usage = "Usage: finicky [options]\n  -config string\n    \tPath to a TOML config\n  -menu\n    \tOpen the menu-bar menu at launch\n  -dry-run\n    \tDo not launch browsers\n  -check-config\n    \tValidate the config and exit without starting the app\n  -explain string\n    \tExplain routing for a URL without opening it or resolving short links\n";
                return Err((0, usage.to_string()));
            }
            "config" => {
                let val = if let Some(v) = inline_val {
                    v.to_string()
                } else if i + 1 < args.len() {
                    i += 1;
                    args[i].clone()
                } else {
                    return Err((2, "flag needs an argument: -config".to_string()));
                };
                opts.config = val;
            }
            "explain" => {
                let val = if let Some(v) = inline_val {
                    v.to_string()
                } else if i + 1 < args.len() {
                    i += 1;
                    args[i].clone()
                } else {
                    return Err((2, "flag needs an argument: -explain".to_string()));
                };
                opts.explain = val;
            }
            "menu" => {
                opts.open_menu = parse_bool_flag(inline_val, "menu")?;
            }
            "dry-run" => {
                opts.dry_run = parse_bool_flag(inline_val, "dry-run")?;
            }
            "check-config" => {
                opts.check_config = parse_bool_flag(inline_val, "check-config")?;
            }
            other => {
                return Err((2, format!("flag provided but not defined: -{other}")));
            }
        }
        i += 1;
    }
    Ok(opts)
}

fn parse_bool_flag(inline: Option<&str>, name: &str) -> Result<bool, (i32, String)> {
    match inline {
        None => Ok(true),
        Some("1" | "t" | "T" | "true" | "TRUE" | "True") => Ok(true),
        Some("0" | "f" | "F" | "false" | "FALSE" | "False") => Ok(false),
        Some(v) => Err((2, format!("invalid boolean value {v:?} for -{name}"))),
    }
}

fn resolve_home_dir(host: &dyn HostBridge) -> Result<String, String> {
    if let Some(dir) = host.get_home_directory() {
        if !dir.is_empty() {
            return Ok(dir);
        }
    }
    if let Ok(dir) = std::env::var("HOME") {
        if !dir.is_empty() {
            return Ok(dir);
        }
    }
    Err("failed to get user home directory".to_string())
}

#[uniffi::export]
pub fn start_finicky(args: Vec<String>, host: Box<dyn HostBridge>) -> LaunchConfig {
    let host: Arc<dyn HostBridge> = Arc::from(host);

    let cli = match parse_cli_args(&args) {
        Ok(opts) => opts,
        Err((code, msg)) => {
            if code == 0 {
                print!("{msg}");
            } else {
                eprintln!("{msg}");
            }
            return LaunchConfig {
                should_run_app: false,
                exit_code: code,
                ..Default::default()
            };
        }
    };

    let home = match resolve_home_dir(host.as_ref()) {
        Ok(h) => h,
        Err(err) => {
            eprintln!("{err}");
            return LaunchConfig {
                should_run_app: false,
                exit_code: 1,
                ..Default::default()
            };
        }
    };

    let validate_home = home.clone();
    let mut store = Store::new(
        home.clone(),
        cli.config,
        Some(Box::new(move |cfg| validate_profiles(cfg, &validate_home))),
    );
    store.reload(true);

    if cli.check_config || !cli.explain.is_empty() {
        if let Some(ref err) = store.last_error {
            eprintln!("{err}");
            return LaunchConfig {
                should_run_app: false,
                exit_code: 1,
                ..Default::default()
            };
        }
        let Some(active) = store.active.as_ref() else {
            eprintln!("no active configuration");
            return LaunchConfig {
                should_run_app: false,
                exit_code: 1,
                ..Default::default()
            };
        };
        if !cli.explain.is_empty() {
            let mut decision = match active.route(&cli.explain, &Opener::default(), None) {
                Ok(d) => d,
                Err(err) => {
                    eprintln!("{err}");
                    return LaunchConfig {
                        should_run_app: false,
                        exit_code: 1,
                        ..Default::default()
                    };
                }
            };
            // Explanations identify the decision without echoing authentication URLs.
            decision.browser.url = "[omitted]".to_string();
            for arg in &mut decision.browser.args {
                *arg = "[omitted]".to_string();
            }
            if let Ok(json) = serde_json::to_string_pretty(&decision) {
                println!("{json}");
            }
        } else {
            println!(
                "Valid: {} ({} rules)",
                store.resolved_path.display(),
                active.file.rules.len()
            );
        }
        return LaunchConfig {
            should_run_app: false,
            exit_code: 0,
            ..Default::default()
        };
    }

    if let Err(err) = logger::setup(&home) {
        logger::error(
            "Could not create diagnostic log",
            &[("error", Value::String(err.to_string()))],
        );
    }

    let metrics = Recorder::new(Path::new(&home).join("Library/Logs/Finicky/timing"));
    metrics.record(Event {
        kind: "session_started".to_string(),
        ..Default::default()
    });
    logger::info(
        "Starting Finicky",
        &[
            ("revision", Value::String(REVISION.to_string())),
            ("built", Value::String(BUILD_DATE.to_string())),
        ],
    );

    let mut attention_required = false;
    publish_config(&store, &home, host.as_ref(), &mut attention_required);

    let default_host = Arc::clone(&host);
    thread::spawn(move || {
        ensure_default_browser(default_host.as_ref());
    });

    let hide_icon = store
        .active
        .as_ref()
        .is_some_and(|cfg| cfg.file.options.hide_icon);
    let initial_keep_running = should_keep_running(false, attention_required, &store);

    let (tx, rx) = mpsc::channel::<AppMessage>();
    let _ = RUNTIME.set(Runtime {
        tx,
        metrics: Arc::clone(&metrics),
    });

    let loop_host = Arc::clone(&host);
    let dry_run = cli.dry_run;
    thread::spawn(move || {
        event_loop(rx, store, home, loop_host, dry_run, attention_required);
    });

    LaunchConfig {
        should_run_app: true,
        exit_code: 0,
        open_menu: cli.open_menu,
        show_status_item: !hide_icon,
        keep_running: initial_keep_running,
    }
}

fn should_keep_running(interactive: bool, attention_required: bool, store: &Store) -> bool {
    interactive
        || attention_required
        || store
            .active
            .as_ref()
            .is_none_or(|cfg| cfg.file.options.keep_running)
}

fn event_loop(
    rx: mpsc::Receiver<AppMessage>,
    mut store: Store,
    home: String,
    host: Arc<dyn HostBridge>,
    dry_run: bool,
    mut attention_required: bool,
) {
    let mut interactive = false;
    let mut next_poll = Instant::now() + Duration::from_secs(1);
    let mut idle_deadline: Option<Instant> =
        if should_keep_running(interactive, attention_required, &store) {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(2))
        };

    let reschedule_idle =
        |interactive: bool, attention: bool, store: &Store, idle: &mut Option<Instant>| {
            if should_keep_running(interactive, attention, store) {
                *idle = None;
            } else {
                *idle = Some(Instant::now() + Duration::from_secs(2));
            }
        };

    loop {
        let now = Instant::now();
        if let Some(deadline) = idle_deadline {
            if now >= deadline {
                if should_keep_running(interactive, attention_required, &store) {
                    idle_deadline = None;
                } else {
                    std::process::exit(0);
                }
            }
        }
        if now >= next_poll {
            if store.reload(false) {
                publish_config(&store, &home, host.as_ref(), &mut attention_required);
                reschedule_idle(interactive, attention_required, &store, &mut idle_deadline);
            }
            next_poll = Instant::now() + Duration::from_secs(1);
        }

        let wait_poll = next_poll.saturating_duration_since(Instant::now());
        let wait = match idle_deadline {
            Some(deadline) => wait_poll.min(deadline.saturating_duration_since(Instant::now())),
            None => wait_poll,
        };

        match rx.recv_timeout(wait) {
            Ok(AppMessage::Url(info)) => {
                timing::record_stage(
                    info.trace.as_ref(),
                    "queue_wait",
                    info.trace
                        .as_ref()
                        .map_or_else(Instant::now, |t| t.received),
                    false,
                );
                let active = store.active.as_deref();
                let eval_res = evaluate_url(
                    active,
                    &info.url,
                    &info.opener,
                    info.trace.as_ref(),
                    dry_run,
                    host.as_ref(),
                );
                let (mut decision, route_err) = match eval_res {
                    Ok(d) => (d, None),
                    Err(err) => {
                        logger::error(
                            "Routing failed; using default browser",
                            &[("error", Value::String(err.clone()))],
                        );
                        (
                            Decision {
                                rule: "default".to_string(),
                                target: String::new(),
                                browser: default_browser(active, &info.url),
                            },
                            Some(err),
                        )
                    }
                };
                if decision.browser.name.is_empty() {
                    decision.browser = default_browser(active, &info.url);
                }
                let background = decision
                    .browser
                    .open_in_background
                    .unwrap_or(info.open_in_background);
                timing::record_event(
                    info.trace.as_ref(),
                    Event {
                        kind: "dispatch_started".to_string(),
                        host: timing::host(&decision.browser.url),
                        app: decision.browser.name.clone(),
                        profile: decision.browser.profile.clone(),
                        background,
                        dry_run,
                        ..Default::default()
                    },
                );
                let start = Instant::now();
                let launch_err = browser::launch_browser(
                    &decision.browser,
                    dry_run,
                    info.open_in_background,
                    Some(&home),
                    info.trace.as_ref(),
                )
                .err();
                timing::record_stage(
                    info.trace.as_ref(),
                    "dispatch_completed",
                    start,
                    launch_err.is_some(),
                );
                let opened = !dry_run && decision.browser.app_type != "none";
                publish_open_result(
                    &store,
                    &home,
                    host.as_ref(),
                    &mut attention_required,
                    route_err.as_deref(),
                    launch_err.as_deref(),
                    opened,
                );
                reschedule_idle(interactive, attention_required, &store, &mut idle_deadline);
            }
            Ok(AppMessage::ReloadRequested) => {
                store.reload(true);
                publish_config(&store, &home, host.as_ref(), &mut attention_required);
                reschedule_idle(interactive, attention_required, &store, &mut idle_deadline);
            }
            Ok(AppMessage::MenuOpened) => {
                interactive = true;
                idle_deadline = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn ensure_default_browser(host: &dyn HostBridge) {
    let http = host
        .get_default_handler("http".to_string())
        .unwrap_or_default();
    let https = host
        .get_default_handler("https".to_string())
        .unwrap_or_default();
    let finicky = host
        .get_default_handler("finicky".to_string())
        .unwrap_or_default();
    if http == BUNDLE_ID && https == BUNDLE_ID && finicky == BUNDLE_ID {
        return;
    }
    let _ = host.set_default_handler(BUNDLE_ID.to_string(), "http".to_string());
    let _ = host.set_default_handler(BUNDLE_ID.to_string(), "https".to_string());
    let _ = host.set_default_handler(BUNDLE_ID.to_string(), "finicky".to_string());
}

/// A successful fallback or dry run must not hide an unresolved error.
pub fn publish_open_result(
    store: &Store,
    home: &str,
    host: &dyn HostBridge,
    attention_required: &mut bool,
    route_err: Option<&str>,
    launch_err: Option<&str>,
    opened: bool,
) {
    if let Some(err) = launch_err {
        logger::error(
            "Could not open link",
            &[("error", Value::String(err.to_string()))],
        );
        status_error(store, home, host, attention_required, err);
    } else if let Some(err) = route_err {
        status_error(store, home, host, attention_required, err);
    } else if opened && *attention_required {
        if let Some(ref err) = store.last_error {
            status_error(store, home, host, attention_required, err);
        } else if store.active.is_some() {
            publish_config(store, home, host, attention_required);
        }
    }
}

pub fn publish_config(
    store: &Store,
    home: &str,
    host: &dyn HostBridge,
    attention_required: &mut bool,
) {
    if let Some(ref err) = store.last_error {
        logger::error(
            "Configuration reload rejected",
            &[
                (
                    "path",
                    Value::String(store.resolved_path.display().to_string()),
                ),
                ("error", Value::String(err.clone())),
            ],
        );
        status_error(store, home, host, attention_required, err);
        return;
    }
    let Some(ref active) = store.active else {
        return;
    };
    *attention_required = false;
    logger::set_verbose(active.file.options.log_requests);
    let loaded_hms = store
        .loaded_at
        .map(logger::format_local_hms)
        .unwrap_or_else(|| "00:00:00".to_string());
    let mut message = format!(
        "Loaded configuration\n{} rules · loaded {loaded_hms}",
        active.file.rules.len()
    );
    for (name, b) in &active.file.browsers {
        message.push('\n');
        message.push_str(name);
        message.push_str(" → ");
        message.push_str(&b.app);
        if !b.profile.is_empty() {
            message.push_str(" (");
            message.push_str(&b.profile);
            message.push(')');
        }
    }
    message.push_str("\n\nBuild: ");
    message.push_str(REVISION);
    logger::info(
        "Loaded configuration",
        &[
            (
                "path",
                Value::String(store.resolved_path.display().to_string()),
            ),
            ("rules", Value::from(active.file.rules.len() as u64)),
        ],
    );
    host.set_status(
        store.resolved_path.display().to_string(),
        message,
        logger::path(home).display().to_string(),
        false,
    );
}

pub fn status_error(
    store: &Store,
    home: &str,
    host: &dyn HostBridge,
    attention_required: &mut bool,
    err: &str,
) {
    let mut message = format!("Finicky needs attention\n{err}");
    if store.active.is_some() {
        let loaded_hms = store
            .loaded_at
            .map(logger::format_local_hms)
            .unwrap_or_else(|| "00:00:00".to_string());
        message.push_str(&format!(
            "\n\nStill using the last valid configuration loaded at {loaded_hms} from {}",
            store.loaded_path.display()
        ));
    } else {
        message.push_str(
            "\n\nNo valid configuration is loaded. Links use Safari until this is fixed.",
        );
    }
    *attention_required = true;
    host.set_status(
        store.resolved_path.display().to_string(),
        message,
        logger::path(home).display().to_string(),
        true,
    );
}

pub fn default_browser(c: Option<&Config>, raw: &str) -> BrowserConfig {
    if let Some(cfg) = c {
        return cfg.default_decision(raw).browser;
    }
    BrowserConfig {
        name: "com.apple.Safari".to_string(),
        app_type: "bundleId".to_string(),
        open_in_background: None,
        profile: String::new(),
        args: Vec::new(),
        url: raw.to_string(),
    }
}

pub fn evaluate_url(
    c: Option<&Config>,
    raw: &str,
    opener: &Opener,
    trace: Option<&Trace>,
    dry_run: bool,
    host: &dyn HostBridge,
) -> Result<Decision, String> {
    let Some(cfg) = c else {
        return Ok(Decision {
            rule: "fallback".to_string(),
            target: String::new(),
            browser: default_browser(None, raw),
        });
    };

    let start = Instant::now();
    let resolved = if !dry_run {
        match shorturl::resolve_url(raw) {
            Ok(url) => {
                timing::record_stage(trace, "resolution", start, false);
                url
            }
            Err(_) => {
                timing::record_stage(trace, "resolution", start, true);
                logger::debug("Short link resolution failed; keeping original URL", &[]);
                raw.to_string()
            }
        }
    } else {
        raw.to_string()
    };

    timing::record_event(
        trace,
        Event {
            kind: "resolved".to_string(),
            host: timing::host(&resolved),
            ..Default::default()
        },
    );

    let start = Instant::now();
    let mod_state = host.get_modifier_keys();
    let mut keys = HashMap::new();
    keys.insert("shift".to_string(), mod_state.shift);
    keys.insert("option".to_string(), mod_state.option);
    keys.insert("command".to_string(), mod_state.command);
    keys.insert("control".to_string(), mod_state.control);
    keys.insert("caps_lock".to_string(), mod_state.caps_lock);
    keys.insert("fn".to_string(), mod_state.fn_key);

    let result = cfg.route(&resolved, opener, Some(&keys));
    timing::record_stage(trace, "routing", start, result.is_err());
    result
}

pub fn validate_profiles(c: &Config, home: &str) -> Result<(), String> {
    for (name, target) in &c.file.browsers {
        if target.profile.is_empty() {
            continue;
        }
        match browser::has_profile(Some(home), &target.app, &target.profile) {
            Ok(true) => {}
            Ok(false) => {
                return Err(format!(
                    "browser {name:?}: profile {:?} was not found in {}; use its Chrome profile name",
                    target.profile, target.app
                ));
            }
            Err(err) => {
                return Err(format!("browser {name:?}:\n{err}"));
            }
        }
    }
    Ok(())
}

#[uniffi::export]
pub fn handle_url(raw_url: String, opener: UrlOpener, open_in_background: bool) {
    let received_wall = SystemTime::now();
    let received_mono = Instant::now();
    let url = if let Some(encoded) = raw_url.strip_prefix("finicky://open/") {
        match base64::engine::general_purpose::STANDARD.decode(encoded) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(_) => {
                    logger::warn("Invalid finicky link encoding", &[]);
                    return;
                }
            },
            Err(_) => {
                logger::warn("Invalid finicky link encoding", &[]);
                return;
            }
        }
    } else {
        raw_url
    };

    let opener = Opener {
        name: opener.name.unwrap_or_default(),
        bundle_id: opener.bundle_id.unwrap_or_default(),
        path: opener.path.unwrap_or_default(),
    };

    let Some(runtime) = RUNTIME.get() else {
        return;
    };
    let trace = runtime
        .metrics
        .begin(&url, received_wall, received_mono, &opener.bundle_id);
    let _ = runtime.tx.send(AppMessage::Url(UrlInfo {
        trace: Some(trace),
        url,
        opener,
        open_in_background,
    }));
}

#[uniffi::export]
pub fn observe_foreground(bundle_id: String) {
    if let Some(runtime) = RUNTIME.get() {
        runtime.metrics.foreground(&bundle_id);
    }
}

#[uniffi::export]
pub fn menu_opened() {
    if let Some(runtime) = RUNTIME.get() {
        let _ = runtime.tx.send(AppMessage::MenuOpened);
    }
}

#[uniffi::export]
pub fn reload_config() {
    if let Some(runtime) = RUNTIME.get() {
        let _ = runtime.tx.send(AppMessage::ReloadRequested);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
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

    struct StubHost;

    impl HostBridge for StubHost {
        fn set_status(&self, _path: String, _message: String, _log_path: String, _failed: bool) {}
        fn get_modifier_keys(&self) -> ModifierKeys {
            ModifierKeys::default()
        }
        fn get_home_directory(&self) -> Option<String> {
            None
        }
        fn get_default_handler(&self, _scheme: String) -> Option<String> {
            None
        }
        fn set_default_handler(&self, _bundle_id: String, _scheme: String) -> bool {
            false
        }
    }

    #[test]
    fn test_offline_evaluation_skips_short_link_network_requests_and_redacts_timing() {
        let cfg = config::parse(
            br#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[browsers.work]
app="Google Chrome"
profile="Work"
[[rules]]
name="short-link"
when='url.host == "bit.ly"'
browser="work"
"#,
        )
        .unwrap();
        let dir = temp_dir("main-offline");
        let recorder = Recorder::new(dir.clone());
        let raw = "https://bit.ly/private?token=TEST_SECRET";
        let trace = recorder.begin(raw, SystemTime::now(), Instant::now(), "com.example.opener");
        let got = evaluate_url(
            Some(&cfg),
            raw,
            &Opener::default(),
            Some(&trace),
            true,
            &StubHost,
        )
        .unwrap();
        recorder.close();

        assert_eq!(got.rule, "short-link");
        assert_eq!(got.browser.profile, "Work");
        assert_eq!(got.browser.url, raw);

        let data = fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert!(
            !data.contains("TEST_SECRET") && !data.contains("/private"),
            "timing leaked URL path or token"
        );
        assert!(data.contains("routing"), "routing timing was not recorded");
        assert!(
            !data.contains("resolution"),
            "dry-run must skip short-link resolution"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_open_result_clears_only_recovered_errors() {
        struct Case {
            name: &'static str,
            attention: bool,
            no_config: bool,
            config_err: Option<&'static str>,
            route_err: Option<&'static str>,
            launch_err: Option<&'static str>,
            opened: bool,
            want_attention: bool,
        }
        let cases = [
            Case {
                name: "successful open clears previous launch error",
                attention: true,
                no_config: false,
                config_err: None,
                route_err: None,
                launch_err: None,
                opened: true,
                want_attention: false,
            },
            Case {
                name: "successful open without previous error stays healthy",
                attention: false,
                no_config: false,
                config_err: None,
                route_err: None,
                launch_err: None,
                opened: true,
                want_attention: false,
            },
            Case {
                name: "successful open preserves rejected configuration warning",
                attention: true,
                no_config: false,
                config_err: Some("invalid configuration"),
                route_err: None,
                launch_err: None,
                opened: true,
                want_attention: true,
            },
            Case {
                name: "successful Safari fallback preserves missing configuration warning",
                attention: true,
                no_config: true,
                config_err: Some("configuration missing"),
                route_err: None,
                launch_err: None,
                opened: true,
                want_attention: true,
            },
            Case {
                name: "successful default browser fallback preserves routing error",
                attention: false,
                no_config: false,
                config_err: None,
                route_err: Some("routing failed"),
                launch_err: None,
                opened: true,
                want_attention: true,
            },
            Case {
                name: "failed open raises warning",
                attention: false,
                no_config: false,
                config_err: None,
                route_err: None,
                launch_err: Some("Chrome handoff outcome unknown"),
                opened: true,
                want_attention: true,
            },
            Case {
                name: "another failed open preserves warning",
                attention: true,
                no_config: false,
                config_err: None,
                route_err: None,
                launch_err: Some("Chrome handoff outcome unknown"),
                opened: true,
                want_attention: true,
            },
            Case {
                name: "dry run or ignored link preserves previous error",
                attention: true,
                no_config: false,
                config_err: None,
                route_err: None,
                launch_err: None,
                opened: false,
                want_attention: true,
            },
        ];

        for tc in cases {
            let dir = temp_dir("open-result");
            let mut store = Store::new(dir.to_string_lossy().into_owned(), String::new(), None);
            if !tc.no_config {
                let cfg = config::parse(
                    br#"default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
"#,
                )
                .unwrap();
                store.active = Some(Arc::new(cfg));
            }
            store.last_error = tc.config_err.map(str::to_string);
            let mut attention = tc.attention;

            publish_open_result(
                &store,
                &dir.to_string_lossy(),
                &StubHost,
                &mut attention,
                tc.route_err,
                tc.launch_err,
                tc.opened,
            );

            assert_eq!(
                attention, tc.want_attention,
                "case {}: attention={attention}, want {}",
                tc.name, tc.want_attention
            );
            assert_eq!(
                store.last_error.as_deref(),
                tc.config_err,
                "case {}: configuration error changed",
                tc.name
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn test_cli_flag_parsing() {
        let args = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();

        let opts = parse_cli_args(&args(&[
            "finicky",
            "--config",
            "/tmp/a.toml",
            "--check-config",
            "--dry-run",
            "-menu=true",
        ]))
        .unwrap();
        assert_eq!(opts.config, "/tmp/a.toml");
        assert!(opts.check_config);
        assert!(opts.dry_run);
        assert!(opts.open_menu);

        let opts = parse_cli_args(&args(&[
            "finicky",
            "-config=/tmp/b.toml",
            "--explain=https://example.com",
        ]))
        .unwrap();
        assert_eq!(opts.config, "/tmp/b.toml");
        assert_eq!(opts.explain, "https://example.com");

        let (code, msg) = parse_cli_args(&args(&["finicky", "--bogus"])).unwrap_err();
        assert_eq!(code, 2);
        assert!(msg.contains("bogus"));
    }
}
