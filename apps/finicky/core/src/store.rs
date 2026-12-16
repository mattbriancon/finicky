//! Configuration discovery, symlink resolution, SHA-256 change detection, and atomic swap.

use crate::config::{self, Config, MAX_CONFIG_BYTES};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

type Validator = Box<dyn Fn(&Config) -> Result<(), String> + Send>;

pub struct Store {
    pub home: String,
    pub custom_path: String,
    pub validate: Option<Validator>,
    pub path: PathBuf,
    pub resolved_path: PathBuf,
    pub active: Option<Arc<Config>>,
    pub last_error: Option<String>,
    pub loaded_at: Option<SystemTime>,
    pub loaded_path: PathBuf,
    fingerprint: String,
}

pub fn paths(home: &str, custom: &str) -> Vec<PathBuf> {
    if !custom.is_empty() {
        let expanded = if let Some(rest) = custom.strip_prefix("~/") {
            Path::new(home).join(rest)
        } else {
            PathBuf::from(custom)
        };
        return vec![expanded];
    }
    let home_path = Path::new(home);
    vec![
        home_path.join(".finicky.toml"),
        home_path.join(".config/finicky.toml"),
        home_path.join(".config/finicky/finicky.toml"),
    ]
}

impl Store {
    pub fn new(home: String, custom_path: String, validate: Option<Validator>) -> Self {
        Self {
            home,
            custom_path,
            validate,
            path: PathBuf::new(),
            resolved_path: PathBuf::new(),
            active: None,
            last_error: None,
            loaded_at: None,
            loaded_path: PathBuf::new(),
            fingerprint: String::new(),
        }
    }

    /// Swaps configurations only after the replacement parses and validates.
    /// Reload is called by the app's event loop, never concurrently.
    pub fn reload(&mut self, force: bool) -> bool {
        let candidates = paths(&self.home, &self.custom_path);
        let mut path = candidates.last().cloned().unwrap_or_default();
        let mut data = Vec::new();
        let mut read_err: Option<String> = None;
        let mut found = false;

        for candidate in candidates {
            match File::open(&candidate) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => {
                    path = candidate;
                    found = true;
                    read_err = Some(err.to_string());
                    break;
                }
                Ok(file) => {
                    path = candidate;
                    found = true;
                    let mut limited = file.take((MAX_CONFIG_BYTES + 1) as u64);
                    if let Err(err) = limited.read_to_end(&mut data) {
                        read_err = Some(err.to_string());
                    }
                    break;
                }
            }
        }

        if !found {
            read_err = Some(format!(
                "no TOML config found; create {} (JavaScript and TypeScript configs are no longer loaded)",
                path.display()
            ));
        }

        let resolved = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let digest = Sha256::digest(&data);
        let fingerprint = format!(
            "{}:{}:{digest:x}:{read_err:?}",
            path.display(),
            resolved.display()
        );
        if !force && fingerprint == self.fingerprint {
            return false;
        }
        self.fingerprint = fingerprint;
        self.path = path;
        self.resolved_path = resolved.clone();

        if let Some(err) = read_err {
            self.last_error = Some(err);
            return true;
        }

        let parsed = config::parse(&data).and_then(|cfg| {
            if let Some(ref validator) = self.validate {
                validator(&cfg)?;
            }
            Ok(cfg)
        });

        match parsed {
            Ok(next) => {
                self.active = Some(Arc::new(next));
                self.last_error = None;
                self.loaded_at = Some(SystemTime::now());
                self.loaded_path = resolved;
            }
            Err(err) => {
                self.last_error = Some(format!("{}: {err}", resolved.display()));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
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
    fn test_reload_keeps_last_valid_config_and_recovers_after_atomic_replacement() {
        let home = temp_dir("store-reload");
        let source = home.join("source.toml");
        let link = home.join(".finicky.toml");
        let valid = "default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\n";
        fs::write(&source, valid).unwrap();
        symlink(&source, &link).unwrap();

        let mut store = Store::new(home.to_string_lossy().into_owned(), String::new(), None);
        assert!(store.reload(false));
        assert!(store.last_error.is_none());
        let original = Arc::clone(store.active.as_ref().unwrap());
        let resolved_source = fs::canonicalize(&source).unwrap();
        assert_eq!(store.resolved_path, resolved_source);
        assert!(!store.reload(false), "unchanged file reloaded");

        let replacement = home.join("replacement.toml");
        fs::write(&replacement, "invalid = [").unwrap();
        fs::rename(&replacement, &source).unwrap();
        assert!(store.reload(false));
        assert!(store.last_error.is_some());
        assert!(
            Arc::ptr_eq(store.active.as_ref().unwrap(), &original),
            "invalid edit replaced last good config"
        );
        assert!(
            !store.reload(false),
            "unchanged invalid file repeated error"
        );

        let other = home.join("other.toml");
        fs::write(&other, valid).unwrap();
        fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
        let resolved_other = fs::canonicalize(&other).unwrap();
        assert!(store.reload(false));
        assert!(store.last_error.is_none());
        assert!(!Arc::ptr_eq(store.active.as_ref().unwrap(), &original));
        assert_eq!(store.resolved_path, resolved_other);

        fs::remove_file(&other).unwrap();
        assert!(store.reload(false));
        assert!(store.last_error.is_some());
        assert!(
            store.active.is_some(),
            "missing file discarded last good config"
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_missing_config_explains_how_to_migrate_legacy_config() {
        let home = temp_dir("store-missing");
        fs::write(home.join(".finicky.ts"), "export default {};").unwrap();
        let mut store = Store::new(home.to_string_lossy().into_owned(), String::new(), None);
        store.reload(false);
        assert!(store.active.is_none());
        let err = store.last_error.as_deref().unwrap_or("");
        assert!(
            err.contains("TypeScript configs are no longer loaded"),
            "error={err:?}"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn test_external_validation_cannot_replace_last_working_configuration() {
        let dir = temp_dir("store-validate");
        let path = dir.join("config.toml");
        fs::write(
            &path,
            "default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\n",
        )
        .unwrap();
        let mut store = Store::new(
            String::new(),
            path.to_string_lossy().into_owned(),
            Some(Box::new(|c| {
                if c.file
                    .browsers
                    .get("chrome")
                    .is_some_and(|b| b.profile == "MissingProfile")
                {
                    return Err("profile MissingProfile does not exist".to_string());
                }
                Ok(())
            })),
        );
        store.reload(true);
        assert!(store.last_error.is_none());
        let active = Arc::clone(store.active.as_ref().unwrap());

        fs::write(
            &path,
            "default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\nprofile=\"MissingProfile\"\n",
        )
        .unwrap();
        store.reload(true);
        assert!(Arc::ptr_eq(store.active.as_ref().unwrap(), &active));
        assert!(store
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("MissingProfile"));

        let _ = fs::remove_dir_all(&dir);
    }
}
