//! Static configuration, fixed for the lifetime of the process.
//!
//! Values come from four layers; the first one that sets a value wins:
//!
//! 1. command-line flags,
//! 2. `NANOCLOUD_*` environment variables (1 and 2 are both handled by `clap`
//!    and arrive here together as [`Overrides`]),
//! 3. `<data dir>/config.toml`,
//! 4. built-in defaults.
//!
//! Only settings that need a restart live here. Settings an admin can change
//! at runtime (public access, read-only mode, ...) are stored in the database
//! instead (see [`crate::db::settings`]).

use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{
    fs::modes::{CreateMode, NewItemModes},
    net::IpNet,
};

/// Name of the configuration file inside the data directory.
pub const CONFIG_FILE_NAME: &str = "config.toml";

/// Name of the database file inside the data directory.
pub const DB_FILE_NAME: &str = "nanocloud.db";

/// Commented template written to `config.toml` on first run.
const CONFIG_TEMPLATE: &str = include_str!("config_template.toml");

/// Name of NanoCloud's private folder inside the storage directory. It holds
/// in-progress uploads and is never listed, served or reachable via the API.
pub const INTERNAL_DIR_NAME: &str = ".nanocloud";

// Built-in defaults. Keep in sync with `config_template.toml` (a unit test
// checks this).
const DEFAULT_BIND: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
pub const DEFAULT_PORT: u16 = 8080;
const DEFAULT_STORAGE_DIR: &str = "storage";
const DEFAULT_BACKUPS_TO_KEEP: usize = 3;
const DEFAULT_COOKIE_SECURE: CookieSecure = CookieSecure::Auto;
/// Loopback only: a reverse proxy on the same machine (the common case).
const DEFAULT_TRUSTED_PROXIES: [&str; 2] = ["127.0.0.1", "::1"];

/// When the session cookie gets the `Secure` attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CookieSecure {
    /// Per request: only when the browser connected over HTTPS, i.e. through
    /// a trusted proxy that says so in `X-Forwarded-Proto` (NanoCloud itself
    /// speaks plain HTTP). Login then works on both `http://LAN-IP` and
    /// `https://` addresses.
    Auto,
    /// Always. Plain-HTTP logins stop working (browsers drop the cookie).
    Always,
    /// Never.
    Never,
}

/// Fully resolved configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Directory holding the database, config file and backups.
    pub data_dir: PathBuf,
    /// IP address to listen on.
    pub bind: IpAddr,
    /// TCP port to listen on.
    pub port: u16,
    /// The shared storage space (absolute, or relative to the working directory).
    pub storage_dir: PathBuf,
    /// Number of automatic database backups to keep.
    pub backups_to_keep: usize,
    /// When the session cookie is marked `Secure`.
    pub cookie_secure: CookieSecure,
    /// Reverse proxies whose `X-Forwarded-For` / `X-Forwarded-Proto` headers
    /// are believed. Requests from anyone else are taken at face value.
    pub trusted_proxies: Vec<IpNet>,
    /// Permissions of the files and folders NanoCloud creates in the
    /// storage (Linux and macOS).
    pub new_items: NewItemModes,
}

/// Values given on the command line or through environment variables.
///
/// `None` means "not given", so the config file or the default applies.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub bind: Option<IpAddr>,
    pub port: Option<u16>,
    /// Resolved against the *working directory* (as users expect for a
    /// command-line path), unlike `storage_dir` in the config file.
    pub storage_dir: Option<PathBuf>,
    pub new_file_mode: Option<CreateMode>,
    pub new_dir_mode: Option<CreateMode>,
}

/// Errors while loading the configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },

    #[error("invalid configuration in {path}: {message}")]
    Parse { path: PathBuf, message: String },

    #[error("invalid configuration: {0}")]
    Invalid(String),
}

/// The on-disk format of `config.toml`. Every field is optional so a partial
/// file is fine; unknown keys are rejected to catch typos early.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSettings {
    bind: Option<IpAddr>,
    port: Option<u16>,
    storage_dir: Option<PathBuf>,
    backups_to_keep: Option<usize>,
    cookie_secure: Option<CookieSecure>,
    trusted_proxies: Option<Vec<IpNet>>,
    new_file_mode: Option<CreateMode>,
    new_dir_mode: Option<CreateMode>,
}

impl Config {
    /// Loads `<data_dir>/config.toml` (if it exists) and merges it with the
    /// overrides and the defaults.
    pub fn load(data_dir: &Path, overrides: Overrides) -> Result<Self, ConfigError> {
        Self::load_from(data_dir, &data_dir.join(CONFIG_FILE_NAME), overrides)
    }

    /// [`load`](Self::load) with the config file at `path` instead, e.g. one
    /// about to be restored into `data_dir`.
    pub fn load_from(
        data_dir: &Path,
        path: &Path,
        overrides: Overrides,
    ) -> Result<Self, ConfigError> {
        let path = path.to_path_buf();
        let file = match std::fs::read_to_string(&path) {
            Ok(text) => parse_file(&text, &path)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => FileSettings::default(),
            Err(source) => return Err(ConfigError::Read { path, source }),
        };
        Self::merge(data_dir, overrides, file)
    }

    /// Applies the precedence rules and validates the result.
    fn merge(
        data_dir: &Path,
        overrides: Overrides,
        file: FileSettings,
    ) -> Result<Self, ConfigError> {
        let storage_dir = match (overrides.storage_dir, file.storage_dir) {
            (Some(dir), _) => dir,
            // A relative path in the config file is relative to the data dir,
            // so the data dir can be moved around as one unit.
            (None, Some(dir)) => data_dir.join(dir),
            (None, None) => data_dir.join(DEFAULT_STORAGE_DIR),
        };

        let config = Self {
            data_dir: data_dir.to_path_buf(),
            bind: overrides.bind.or(file.bind).unwrap_or(DEFAULT_BIND),
            port: overrides.port.or(file.port).unwrap_or(DEFAULT_PORT),
            storage_dir,
            backups_to_keep: file.backups_to_keep.unwrap_or(DEFAULT_BACKUPS_TO_KEEP),
            cookie_secure: file.cookie_secure.unwrap_or(DEFAULT_COOKIE_SECURE),
            trusted_proxies: file.trusted_proxies.unwrap_or_else(default_trusted_proxies),
            new_items: NewItemModes {
                file: overrides
                    .new_file_mode
                    .or(file.new_file_mode)
                    .unwrap_or_default(),
                dir: overrides
                    .new_dir_mode
                    .or(file.new_dir_mode)
                    .unwrap_or_default(),
            },
        };
        config.validate()?;
        Ok(config)
    }

    /// Rejects combinations that would be unsafe or meaningless.
    fn validate(&self) -> Result<(), ConfigError> {
        if self.backups_to_keep == 0 {
            return Err(ConfigError::Invalid(
                "backups_to_keep must be at least 1".into(),
            ));
        }

        // NanoCloud must be able to read and change what it creates: a
        // mode without these bits would lock it out of its own uploads.
        if let CreateMode::Exact(mode) = self.new_items.file
            && mode & 0o600 != 0o600
        {
            return Err(ConfigError::Invalid(format!(
                "new_file_mode {mode:04o} must let the owner read and write (at least 0600)"
            )));
        }
        if let CreateMode::Exact(mode) = self.new_items.dir
            && mode & 0o700 != 0o700
        {
            return Err(ConfigError::Invalid(format!(
                "new_dir_mode {mode:04o} must give the owner full access (at least 0700)"
            )));
        }

        // If the data dir were inside the storage dir, the database and its
        // backups would be listed and downloadable as ordinary files.
        // (Paths are compared lexically; both come from the same base.)
        if self.data_dir.starts_with(&self.storage_dir) {
            return Err(ConfigError::Invalid(format!(
                "the data directory ({}) must not be inside the storage directory ({})",
                self.data_dir.display(),
                self.storage_dir.display()
            )));
        }
        Ok(())
    }

    /// `<data>/config.toml`
    pub fn config_file(&self) -> PathBuf {
        self.data_dir.join(CONFIG_FILE_NAME)
    }

    /// `<data>/nanocloud.db`
    pub fn db_file(&self) -> PathBuf {
        db_file(&self.data_dir)
    }

    /// `<data>/backups/` — automatic and manual database snapshots.
    pub fn backups_dir(&self) -> PathBuf {
        self.data_dir.join("backups")
    }

    /// `<storage>/.nanocloud/` — NanoCloud's private folder in the storage.
    pub fn internal_dir(&self) -> PathBuf {
        self.storage_dir.join(INTERNAL_DIR_NAME)
    }

    /// `<storage>/.nanocloud/uploads/` — in-progress upload files.
    ///
    /// Kept on the same filesystem as the storage so finishing an upload is
    /// an atomic rename instead of a copy.
    pub fn uploads_dir(&self) -> PathBuf {
        self.internal_dir().join("uploads")
    }
}

fn default_trusted_proxies() -> Vec<IpNet> {
    DEFAULT_TRUSTED_PROXIES
        .iter()
        .map(|net| net.parse().expect("built-in default is valid"))
        .collect()
}

/// Location of the database file for a given data directory. Used by CLI
/// commands that need the database but not the full configuration.
pub fn db_file(data_dir: &Path) -> PathBuf {
    data_dir.join(DB_FILE_NAME)
}

/// Writes the commented config template unless a config file already exists.
/// Returns `true` if the file was created.
pub fn write_template_if_missing(data_dir: &Path) -> io::Result<bool> {
    use std::io::Write;

    let path = data_dir.join(CONFIG_FILE_NAME);
    // `create_new` fails if the file exists, so a user's file is never
    // overwritten — even if two processes start at the same time.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut file) => {
            file.write_all(CONFIG_TEMPLATE.as_bytes())?;
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

fn parse_file(text: &str, path: &Path) -> Result<FileSettings, ConfigError> {
    toml::from_str(text).map_err(|err| ConfigError::Parse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_str(text: &str, overrides: Overrides) -> Result<Config, ConfigError> {
        let file = parse_file(text, Path::new("config.toml"))?;
        Config::merge(Path::new("/srv/data"), overrides, file)
    }

    #[test]
    fn defaults_apply_when_nothing_is_set() {
        let config = load_str("", Overrides::default()).unwrap();
        assert_eq!(config.bind, DEFAULT_BIND);
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.storage_dir, Path::new("/srv/data/storage"));
        assert_eq!(config.backups_to_keep, DEFAULT_BACKUPS_TO_KEEP);
    }

    #[test]
    fn file_overrides_defaults_and_flags_override_file() {
        let text = "port = 9000\nbind = \"127.0.0.1\"\nstorage_dir = \"files\"\n";

        let from_file = load_str(text, Overrides::default()).unwrap();
        assert_eq!(from_file.port, 9000);
        assert_eq!(from_file.bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
        // Relative to the data dir.
        assert_eq!(from_file.storage_dir, Path::new("/srv/data/files"));

        let overrides = Overrides {
            port: Some(7000),
            storage_dir: Some("/mnt/disk".into()),
            ..Overrides::default()
        };
        let from_flags = load_str(text, overrides).unwrap();
        assert_eq!(from_flags.port, 7000);
        assert_eq!(from_flags.bind, IpAddr::V4(Ipv4Addr::LOCALHOST)); // still from file
        assert_eq!(from_flags.storage_dir, Path::new("/mnt/disk"));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let err = load_str("prot = 9000\n", Overrides::default()).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }), "{err}");
    }

    #[test]
    fn data_dir_inside_storage_is_rejected() {
        let overrides = Overrides {
            storage_dir: Some("/srv".into()),
            ..Overrides::default()
        };
        let err = load_str("", overrides).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)), "{err}");
    }

    #[test]
    fn proxy_and_cookie_settings_parse() {
        let text =
            "cookie_secure = \"always\"\ntrusted_proxies = [\"172.16.0.0/12\", \"10.0.0.5\"]\n";
        let config = load_str(text, Overrides::default()).unwrap();
        assert_eq!(config.cookie_secure, CookieSecure::Always);
        assert_eq!(config.trusted_proxies.len(), 2);

        let err = load_str(
            "trusted_proxies = [\"10.0.0.0/33\"]\n",
            Overrides::default(),
        );
        assert!(err.is_err());
        let err = load_str("cookie_secure = \"yes\"\n", Overrides::default());
        assert!(err.is_err());
    }

    #[test]
    fn new_file_and_folder_modes_are_read_from_config() {
        let defaults = load_str("", Overrides::default()).unwrap();
        assert!(defaults.new_items.is_system());

        let text = "new_file_mode = \"0664\"\nnew_dir_mode = \"2775\"\n";
        assert!(load_str(text, Overrides::default()).is_err(), "no setgid");

        let text = "new_file_mode = \"0664\"\nnew_dir_mode = \"775\"\n";
        let config = load_str(text, Overrides::default()).unwrap();
        assert_eq!(config.new_items.file, CreateMode::Exact(0o664));
        assert_eq!(config.new_items.dir, CreateMode::Exact(0o775));

        // A flag (or environment variable) wins, "system" included.
        let overrides = Overrides {
            new_dir_mode: Some(CreateMode::System),
            ..Overrides::default()
        };
        let config = load_str(text, overrides).unwrap();
        assert_eq!(config.new_items.file, CreateMode::Exact(0o664));
        assert_eq!(config.new_items.dir, CreateMode::System);

        // Unquoted numbers are decimal in TOML: refused with a hint.
        let err = load_str("new_file_mode = 664\n", Overrides::default()).unwrap_err();
        assert!(err.to_string().contains("in quotes"), "{err}");
        // NanoCloud must keep access to what it creates.
        assert!(load_str("new_file_mode = \"0444\"\n", Overrides::default()).is_err());
        assert!(load_str("new_dir_mode = \"0577\"\n", Overrides::default()).is_err());
        assert!(load_str("new_dir_mode = \"0700\"\n", Overrides::default()).is_ok());
    }

    #[test]
    fn keeping_zero_backups_is_rejected() {
        let err = load_str("backups_to_keep = 0\n", Overrides::default()).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)), "{err}");
    }

    /// The template must document exactly the built-in defaults: uncommenting
    /// every setting must give the same result as an empty file.
    #[test]
    fn config_template_matches_the_defaults() {
        let uncommented: String = CONFIG_TEMPLATE
            .lines()
            .filter_map(|line| line.strip_prefix("# "))
            .filter(|line| line.contains(" = "))
            .map(|line| format!("{line}\n"))
            .collect();

        let from_template = load_str(&uncommented, Overrides::default()).unwrap();
        let defaults = load_str("", Overrides::default()).unwrap();
        assert_eq!(from_template.bind, defaults.bind);
        assert_eq!(from_template.port, defaults.port);
        assert_eq!(from_template.storage_dir, defaults.storage_dir);
        assert_eq!(from_template.backups_to_keep, defaults.backups_to_keep);
        assert_eq!(from_template.cookie_secure, defaults.cookie_secure);
        assert_eq!(from_template.trusted_proxies, defaults.trusted_proxies);
        assert_eq!(from_template.new_items, defaults.new_items);
        // Every key in FileSettings appears in the template.
        assert_eq!(uncommented.lines().count(), 8, "{uncommented}");
    }
}
