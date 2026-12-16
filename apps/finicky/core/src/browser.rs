//! Browser launching and Chromium profile discovery.

use crate::chrome_handoff::{handoff_eligible, try_chrome_handoff};
use crate::logger;
use crate::timing::{self, Trace};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Instant;

const BROWSERS_JSON: &str = include_str!("browsers.json");

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserConfig {
    pub name: String,
    #[serde(rename = "appType")]
    pub app_type: String,
    #[serde(rename = "openInBackground")]
    pub open_in_background: Option<bool>,
    pub profile: String,
    pub args: Vec<String>,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BrowserInfo {
    config_dir_relative: String,
    id: String,
    app_name: String,
    #[serde(rename = "type")]
    browser_type: String,
}

fn browsers_list() -> Result<&'static [BrowserInfo], String> {
    static BROWSERS: OnceLock<Result<Vec<BrowserInfo>, String>> = OnceLock::new();
    match BROWSERS.get_or_init(|| {
        serde_json::from_str::<Vec<BrowserInfo>>(BROWSERS_JSON)
            .map_err(|e| format!("cannot load browser metadata: {e}"))
    }) {
        Ok(list) => Ok(list.as_slice()),
        Err(err) => Err(err.clone()),
    }
}

#[derive(Debug)]
pub struct ProfileError {
    pub message: String,
    pub source_io: Option<io::Error>,
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProfileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source_io
            .as_ref()
            .map(|e| e as &(dyn std::error::Error + 'static))
    }
}

impl ProfileError {
    fn from_io(err: io::Error) -> Self {
        let message = err.to_string();
        Self {
            message,
            source_io: Some(err),
        }
    }

    fn from_msg(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source_io: None,
        }
    }

    pub fn is_permission_denied(&self) -> bool {
        if let Some(ref io_err) = self.source_io {
            if io_err.kind() == io::ErrorKind::PermissionDenied {
                return true;
            }
            if matches!(io_err.raw_os_error(), Some(libc::EPERM | libc::EACCES)) {
                return true;
            }
        }
        false
    }
}

pub fn launch_browser(
    config: &BrowserConfig,
    dry_run: bool,
    open_in_background_by_default: bool,
    home: Option<&str>,
    trace: Option<&Trace>,
) -> Result<(), String> {
    launch_browser_with_resolver(
        config,
        dry_run,
        open_in_background_by_default,
        home,
        trace,
        |identifier, profile| resolve_browser_profile_argument(home, identifier, profile),
    )
}

pub fn launch_browser_with_resolver<F>(
    config: &BrowserConfig,
    dry_run: bool,
    open_in_background_by_default: bool,
    home: Option<&str>,
    trace: Option<&Trace>,
    resolve_profile: F,
) -> Result<(), String>
where
    F: FnOnce(&str, &str) -> Result<Option<String>, String>,
{
    launch_browser_with_hooks(
        config,
        dry_run,
        open_in_background_by_default,
        home,
        trace,
        resolve_profile,
        run_open_command,
    )
}

fn launch_browser_with_hooks<F, R>(
    config: &BrowserConfig,
    dry_run: bool,
    open_in_background_by_default: bool,
    home: Option<&str>,
    trace: Option<&Trace>,
    resolve_profile: F,
    run_open: R,
) -> Result<(), String>
where
    F: FnOnce(&str, &str) -> Result<Option<String>, String>,
    R: FnOnce(&[String], Option<&Trace>) -> Result<(), String>,
{
    if config.app_type == "none" {
        logger::info("AppType is 'none', not launching any browser", &[]);
        return Ok(());
    }

    logger::info(
        "Starting browser",
        &[
            ("name", Value::String(config.name.clone())),
            ("url", Value::String(config.url.clone())),
        ],
    );

    let open_in_background = config
        .open_in_background
        .unwrap_or(open_in_background_by_default);

    let profile_start = Instant::now();
    let profile_res = resolve_profile(&config.name, &config.profile);
    let profile_failed = match &profile_res {
        Err(_) => true,
        Ok(None) => !config.profile.is_empty(),
        Ok(Some(_)) => false,
    };
    timing::record_stage(trace, "profile_lookup", profile_start, profile_failed);
    let profile_argument = profile_res?;

    if let Some(ref prof_arg) = profile_argument {
        if handoff_eligible(config, prof_arg, open_in_background, dry_run) {
            let result = try_chrome_handoff(home, prof_arg, &config.url, trace);
            if result.status == "acknowledged" {
                return Ok(());
            }
            if !result.may_fallback() {
                return Err(format!(
                    "Chrome handoff outcome is unknown ({}); not retried to avoid duplicate tabs",
                    result.reason
                ));
            }
        }
    }

    let open_args = build_open_args(
        config,
        open_in_background_by_default,
        profile_argument.as_deref(),
    );

    if dry_run {
        logger::debug("Would run command (dry run)", &[]);
        return Ok(());
    }
    logger::debug("Run command", &[]);

    run_open(&open_args, trace)
}

fn run_open_command(open_args: &[String], trace: Option<&Trace>) -> Result<(), String> {
    let command_start = Instant::now();
    let child = match Command::new("open")
        .args(open_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => {
            timing::record_stage(trace, "command_start", command_start, false);
            c
        }
        Err(err) => {
            timing::record_stage(trace, "command_start", command_start, true);
            return Err(err.to_string());
        }
    };

    let wait_start = Instant::now();
    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(err) => {
            timing::record_stage(trace, "command_wait", wait_start, true);
            return Err(format!("command failed: {err}"));
        }
    };
    let failed = !output.status.success();
    timing::record_stage(trace, "command_wait", wait_start, failed);

    if !output.stderr.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        logger::error(
            "Command returned error",
            &[("error", Value::String(stderr))],
        );
    }
    if !output.stdout.is_empty() {
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        logger::debug(
            "Command returned output",
            &[("output", Value::String(stdout))],
        );
    }

    if failed {
        return Err(format!("command failed: {}", output.status));
    }

    Ok(())
}

pub fn resolve_browser_profile_argument(
    home: Option<&str>,
    identifier: &str,
    profile: &str,
) -> Result<Option<String>, String> {
    let browsers = browsers_list()?;
    let Some(matched) = browsers
        .iter()
        .find(|b| b.id == identifier || b.app_name == identifier)
    else {
        return Ok(None);
    };

    logger::debug(
        "Browser found in browsers.json",
        &[
            ("identifier", Value::String(identifier.to_string())),
            ("type", Value::String(matched.browser_type.clone())),
        ],
    );

    if !profile.is_empty() {
        if matched.browser_type == "Chromium" {
            let Some(home_dir) = home.filter(|h| !h.is_empty()) else {
                return Err(
                    "cannot locate browser profile data: failed to get user home directory"
                        .to_string(),
                );
            };
            let local_state_path = Path::new(home_dir)
                .join("Library/Application Support")
                .join(&matched.config_dir_relative)
                .join("Local State");
            match parse_profiles(&local_state_path, profile) {
                Ok(Some(profile_path)) => {
                    return Ok(Some(format!("--profile-directory={profile_path}")));
                }
                Ok(None) => {}
                Err(err) => {
                    return Err(profile_lookup_error(&matched.app_name, err).message);
                }
            }
        } else {
            logger::info(
                "Browser is not a Chromium browser, skipping profile detection",
                &[("identifier", Value::String(identifier.to_string()))],
            );
        }
    }

    Ok(None)
}

pub fn profile_lookup_error(app: &str, err: ProfileError) -> ProfileError {
    if err.is_permission_denied() {
        let message = format!(
            "macOS blocked access to {app} profile data.\nAllow Finicky to access {app} in:\nSystem Settings > Privacy & Security > Files & Folders\nThen reload the config.\nDetails: {}",
            err.message
        );
        return ProfileError {
            message,
            source_io: err.source_io,
        };
    }
    let message = format!("cannot load {app} profile data: {}", err.message);
    ProfileError {
        message,
        source_io: err.source_io,
    }
}

pub fn parse_profiles(
    local_state_path: &Path,
    profile: &str,
) -> Result<Option<String>, ProfileError> {
    let data = fs::read(local_state_path).map_err(ProfileError::from_io)?;
    let local_state: Value = serde_json::from_slice(&data)
        .map_err(|e| ProfileError::from_msg(format!("invalid Local State JSON: {e}")))?;

    let profiles = local_state
        .get("profile")
        .and_then(Value::as_object)
        .ok_or_else(|| ProfileError::from_msg("Local State is missing the profile section"))?;

    let info_cache = profiles
        .get("info_cache")
        .and_then(Value::as_object)
        .ok_or_else(|| ProfileError::from_msg("Local State is missing profile.info_cache"))?;

    // Look for the specified profile by display name.
    for (profile_path, info) in info_cache {
        if let Some(name) = info.get("name").and_then(Value::as_str) {
            if name == profile {
                logger::debug(
                    "Found profile by name",
                    &[
                        ("name", Value::String(name.to_string())),
                        ("path", Value::String(profile_path.clone())),
                    ],
                );
                return Ok(Some(profile_path.clone()));
            }
        }
    }

    // Fall back to matching by profile folder name.
    logger::debug(
        "Could not find profile in browser profiles, trying to find by profile path",
        &[("profile", Value::String(profile.to_string()))],
    );
    for (profile_path, info) in info_cache {
        if profile_path == profile {
            if let Some(name) = info.get("name").and_then(Value::as_str) {
                logger::warn(
                    "Found profile using profile path",
                    &[
                        ("path", Value::String(profile_path.clone())),
                        ("name", Value::String(name.to_string())),
                        (
                            "suggestion",
                            Value::String("Please use the profile name instead".to_string()),
                        ),
                    ],
                );
            }
            return Ok(Some(profile_path.clone()));
        }
    }

    let mut profile_names: Vec<&str> = info_cache
        .values()
        .filter_map(|info| info.get("name").and_then(Value::as_str))
        .collect();
    profile_names.sort_unstable();
    logger::warn(
        "Could not find profile in browser profiles.",
        &[
            ("Expected profile", Value::String(profile.to_string())),
            (
                "Available profiles",
                Value::String(profile_names.join(", ")),
            ),
        ],
    );

    Ok(None)
}

pub fn build_open_args(
    config: &BrowserConfig,
    open_in_background_by_default: bool,
    profile_argument: Option<&str>,
) -> Vec<String> {
    let mut open_args: Vec<String> = if config.app_type == "bundleId" {
        vec!["-b".to_string(), config.name.clone()]
    } else {
        vec!["-a".to_string(), config.name.clone()]
    };

    let open_in_background = config
        .open_in_background
        .unwrap_or(open_in_background_by_default);

    if open_in_background {
        open_args.push("-g".to_string());
    }

    let has_custom_args = !config.args.is_empty();

    // Add -n flag if profile is used (required for profile switching).
    if profile_argument.is_some() {
        open_args.push("-n".to_string());
    }

    // Add --args if we have profile args or custom args.
    if profile_argument.is_some() || has_custom_args {
        if !config.args.iter().any(|a| a == "--args") {
            open_args.push("--args".to_string());
        }
        if let Some(prof_arg) = profile_argument {
            open_args.push(prof_arg.to_string());
        }
        if has_custom_args {
            open_args.extend(config.args.iter().cloned());
        } else {
            open_args.push(config.url.clone());
        }
    } else {
        open_args.push(config.url.clone());
    }

    open_args
}

/// Checks the same profile resolution used by the launcher.
pub fn has_profile(home: Option<&str>, identifier: &str, profile: &str) -> Result<bool, String> {
    Ok(resolve_browser_profile_argument(home, identifier, profile)?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn test_parse_profiles_distinguishes_missing_profiles_from_file_errors() {
        struct Case {
            name: &'static str,
            data: &'static str,
            profile: &'static str,
            missing_file: bool,
            want_path: Option<&'static str>,
            want_error: &'static str,
        }
        let cases = [
            Case {
                name: "finds profile by display name",
                data: r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}"#,
                profile: "Work",
                missing_file: false,
                want_path: Some("Profile 1"),
                want_error: "",
            },
            Case {
                name: "finds profile by directory name",
                data: r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}"#,
                profile: "Profile 1",
                missing_file: false,
                want_path: Some("Profile 1"),
                want_error: "",
            },
            Case {
                name: "readable valid data does not contain requested profile",
                data: r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}"#,
                profile: "Gov",
                missing_file: false,
                want_path: None,
                want_error: "",
            },
            Case {
                name: "empty profile cache does not contain requested profile",
                data: r#"{"profile":{"info_cache":{}}}"#,
                profile: "Work",
                missing_file: false,
                want_path: None,
                want_error: "",
            },
            Case {
                name: "missing file returns filesystem error",
                data: "",
                profile: "Work",
                missing_file: true,
                want_path: None,
                want_error: "No such file",
            },
            Case {
                name: "invalid JSON returns parse error",
                data: "{",
                profile: "Work",
                missing_file: false,
                want_path: None,
                want_error: "invalid Local State JSON",
            },
            Case {
                name: "missing profile section returns format error",
                data: "{}",
                profile: "Work",
                missing_file: false,
                want_path: None,
                want_error: "missing the profile section",
            },
            Case {
                name: "missing profile cache returns format error",
                data: r#"{"profile":{}}"#,
                profile: "Work",
                missing_file: false,
                want_path: None,
                want_error: "missing profile.info_cache",
            },
        ];

        for tc in cases {
            let dir = temp_dir("profiles");
            let path = dir.join("Local State");
            if !tc.missing_file {
                fs::write(&path, tc.data).unwrap();
            }
            let res = parse_profiles(&path, tc.profile);
            if tc.want_error.is_empty() {
                let got = res.unwrap_or_else(|e| panic!("case {}: unexpected err {e}", tc.name));
                assert_eq!(got.as_deref(), tc.want_path, "case {}", tc.name);
            } else {
                let err = res.expect_err(&format!("case {}: expected error", tc.name));
                assert!(
                    err.to_string().contains(tc.want_error),
                    "case {}: error={err:?}, want {:?}",
                    tc.name,
                    tc.want_error
                );
                if tc.missing_file {
                    assert_eq!(
                        err.source_io.as_ref().map(io::Error::kind),
                        Some(io::ErrorKind::NotFound),
                        "case {}: filesystem error lost",
                        tc.name
                    );
                }
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn test_profile_lookup_errors_describe_macos_denials_without_claiming_profile_is_missing() {
        struct Case {
            name: &'static str,
            err: ProfileError,
            deny: bool,
        }
        let cases = [
            Case {
                name: "macOS privacy denial",
                err: ProfileError::from_io(io::Error::from_raw_os_error(libc::EPERM)),
                deny: true,
            },
            Case {
                name: "filesystem access denial",
                err: ProfileError::from_io(io::Error::from_raw_os_error(libc::EACCES)),
                deny: true,
            },
            Case {
                name: "missing file",
                err: ProfileError::from_io(io::Error::from_raw_os_error(libc::ENOENT)),
                deny: false,
            },
            Case {
                name: "malformed profile data",
                err: ProfileError::from_msg("invalid Local State JSON"),
                deny: false,
            },
        ];

        for tc in cases {
            let err = profile_lookup_error("Google Chrome", tc.err);
            let message = err.to_string();
            assert!(
                !message.contains("profile was not found")
                    && !message.contains("use its Chrome profile name"),
                "case {}: read error reported as missing profile: {message}",
                tc.name
            );
            if tc.deny {
                for want in [
                    "macOS blocked access to Google Chrome profile data",
                    "Allow Finicky to access Google Chrome",
                    "System Settings > Privacy & Security > Files & Folders",
                    "reload the config",
                ] {
                    assert!(
                        message.contains(want),
                        "case {}: permission error {message:?} missing {want:?}",
                        tc.name
                    );
                }
            } else {
                assert!(
                    message.starts_with("cannot load Google Chrome profile data:"),
                    "case {}: unexpected message {message:?}",
                    tc.name
                );
            }
        }
    }

    #[test]
    fn test_launch_arguments_match_stock() {
        let url = "https://example.com/path?token=TEST_SECRET";
        struct Case {
            config: BrowserConfig,
            want: Vec<&'static str>,
        }
        let cases = [
            Case {
                config: BrowserConfig {
                    name: "Google Chrome".to_string(),
                    profile: "Default".to_string(),
                    open_in_background: Some(false),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec![
                    "-a",
                    "Google Chrome",
                    "-n",
                    "--args",
                    "--profile-directory=Default",
                    url,
                ],
            },
            Case {
                config: BrowserConfig {
                    name: "Google Chrome".to_string(),
                    profile: "Profile 1".to_string(),
                    open_in_background: Some(false),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec![
                    "-a",
                    "Google Chrome",
                    "-n",
                    "--args",
                    "--profile-directory=Profile 1",
                    url,
                ],
            },
            Case {
                config: BrowserConfig {
                    name: "Google Chrome".to_string(),
                    profile: "Default".to_string(),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec![
                    "-a",
                    "Google Chrome",
                    "-g",
                    "-n",
                    "--args",
                    "--profile-directory=Default",
                    url,
                ],
            },
            Case {
                config: BrowserConfig {
                    name: "Firefox".to_string(),
                    open_in_background: Some(false),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec!["-a", "Firefox", url],
            },
            Case {
                config: BrowserConfig {
                    name: "us.zoom.xos".to_string(),
                    app_type: "bundleId".to_string(),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec!["-b", "us.zoom.xos", "-g", url],
            },
            Case {
                config: BrowserConfig {
                    name: "Spotify".to_string(),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec!["-a", "Spotify", "-g", url],
            },
            Case {
                config: BrowserConfig {
                    name: "Google Chrome".to_string(),
                    open_in_background: Some(true),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec!["-a", "Google Chrome", "-g", url],
            },
            Case {
                config: BrowserConfig {
                    name: "Google Chrome".to_string(),
                    args: vec![
                        "--new-window".to_string(),
                        "https://example.com".to_string(),
                    ],
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec![
                    "-a",
                    "Google Chrome",
                    "-g",
                    "--args",
                    "--new-window",
                    "https://example.com",
                ],
            },
            Case {
                config: BrowserConfig {
                    name: "Google Chrome".to_string(),
                    profile: "MissingProfile".to_string(),
                    url: url.to_string(),
                    ..Default::default()
                },
                want: vec!["-a", "Google Chrome", "-g", url],
            },
        ];

        for (i, tc) in cases.iter().enumerate() {
            let prof_arg = match tc.config.profile.as_str() {
                "Default" | "Profile 1" => {
                    Some(format!("--profile-directory={}", tc.config.profile))
                }
                _ => None,
            };
            let got = build_open_args(&tc.config, true, prof_arg.as_deref());
            let want: Vec<String> = tc.want.iter().map(|s| (*s).to_string()).collect();
            assert_eq!(got, want, "case {i} arguments changed");
        }
    }

    #[test]
    fn test_launch_browser_returns_profile_read_errors_without_opening_an_unspecified_profile() {
        struct Case {
            name: &'static str,
            errno: i32,
        }
        let cases = [
            Case {
                name: "macOS privacy denial (EPERM)",
                errno: libc::EPERM,
            },
            Case {
                name: "filesystem access denial (EACCES)",
                errno: libc::EACCES,
            },
        ];

        let cfg = BrowserConfig {
            name: "Google Chrome".to_string(),
            profile: "Work".to_string(),
            url: "https://example.com/".to_string(),
            ..Default::default()
        };

        for tc in cases {
            let underlying = io::Error::from_raw_os_error(tc.errno);
            let underlying_text = underlying.to_string();
            let lookup_err =
                profile_lookup_error("Google Chrome", ProfileError::from_io(underlying)).message;

            let mut launched = false;
            let err = launch_browser_with_hooks(
                &cfg,
                false,
                false,
                None,
                None,
                |app, profile| {
                    assert_eq!(
                        (app, profile),
                        ("Google Chrome", "Work"),
                        "case {}: unexpected lookup args",
                        tc.name
                    );
                    Err(lookup_err.clone())
                },
                |_args, _trace| {
                    launched = true;
                    Ok(())
                },
            )
            .expect_err(&format!(
                "case {}: expected profile read error to propagate",
                tc.name
            ));

            assert!(
                !launched,
                "case {}: browser was launched despite profile lookup failure",
                tc.name
            );
            assert!(
                err.contains(&underlying_text),
                "case {}: launch error {err:?} did not preserve OS denial {underlying_text:?}",
                tc.name
            );
            assert!(
                err.contains("macOS blocked access to Google Chrome profile data"),
                "case {}: launch error {err:?} did not explain the blocked access",
                tc.name
            );

            let resolver_err =
                launch_browser_with_resolver(&cfg, false, false, None, None, |_, _| {
                    Err(lookup_err.clone())
                })
                .expect_err(&format!(
                    "case {}: launch_browser_with_resolver must propagate profile read error",
                    tc.name
                ));
            assert_eq!(resolver_err, err, "case {}: seam mismatch", tc.name);
        }
    }
}
