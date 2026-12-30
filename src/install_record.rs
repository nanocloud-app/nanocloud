//! The installation record, `install.env`: what an installer put where.
//!
//! `install.sh` and `install.ps1` write it after a successful installation,
//! the uninstallers read it, and every `nanocloud` command uses it to find
//! the data directory of the installation without `--data` (see
//! `cli::location`). It is a list of shell-style `KEY='value'` lines:
//!
//! ```text
//! # Written by install.sh; read by the uninstaller and by nanocloud.
//! MODE='system'
//! DATA_DIR='/var/lib/nanocloud'
//! SERVICE_KIND='systemd_system'
//! SERVICE_NAME='nanocloud'
//! SERVICE_USER='nanocloud'
//! ```
//!
//! A user installation's record comes first, then the system-wide one, the
//! same order the installers and uninstallers use:
//!
//! | Platform | User installation | System-wide installation |
//! |---|---|---|
//! | Linux, macOS | `$XDG_CONFIG_HOME/nanocloud` (`~/.config/nanocloud`) | `/etc/nanocloud` |
//! | Windows | `%APPDATA%\nanocloud` | `%ProgramData%\nanocloud` |

use std::{
    io,
    path::{Path, PathBuf},
};

/// The record's file name, in each of the [`search_paths`] directories.
pub const FILE_NAME: &str = "install.env";

/// What the installer recorded. Only the parts `nanocloud` itself needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRecord {
    /// The record file this was read from.
    pub file: PathBuf,
    /// The installation's data directory (database, `config.toml`).
    pub data_dir: PathBuf,
    /// How NanoCloud is started automatically, when it is.
    pub service: Option<Service>,
}

/// The installed service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub kind: ServiceKind,
    /// The unit, agent or task name (`nanocloud`).
    pub name: String,
    /// The account the service runs as, for a system-wide systemd service.
    pub user: Option<String>,
}

/// The installers' `SERVICE_KIND` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceKind {
    /// A system-wide systemd unit (sandboxed, runs as `SERVICE_USER`).
    SystemdSystem,
    /// A systemd user unit.
    SystemdUser,
    /// A macOS LaunchAgent.
    Launchd,
    /// A Windows scheduled task (`task_system` or `task_user`).
    WindowsTask,
}

/// A record that exists but cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error("cannot read the installation record {file}: {cause}")]
    Read { file: PathBuf, cause: io::Error },

    #[error("the installation record {file} has no {key}")]
    Missing { file: PathBuf, key: &'static str },

    #[error("the installation record {file} names a relative data directory ({dir})")]
    Relative { file: PathBuf, dir: PathBuf },
}

/// Finds the record of the installation on this machine: the first of the
/// [`search_paths`] that exists. `Ok(None)` when there is none.
pub fn find() -> Result<Option<InstallRecord>, RecordError> {
    find_in(&search_paths())
}

/// Like [`find`], in the given record files.
pub fn find_in(files: &[PathBuf]) -> Result<Option<InstallRecord>, RecordError> {
    for file in files {
        match std::fs::read_to_string(file) {
            Ok(text) => return parse(file, &text).map(Some),
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(cause) => {
                return Err(RecordError::Read {
                    file: file.clone(),
                    cause,
                });
            }
        }
    }
    Ok(None)
}

/// Where the installers write the record, in the order to look: the user
/// installation's first, then the system-wide one.
pub fn search_paths() -> Vec<PathBuf> {
    let env_dir = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let dirs: Vec<PathBuf> = if cfg!(windows) {
        [env_dir("APPDATA"), env_dir("ProgramData")]
            .into_iter()
            .flatten()
            .map(|dir| dir.join("nanocloud"))
            .collect()
    } else {
        // As install.sh: $XDG_CONFIG_HOME, else ~/.config.
        let user =
            env_dir("XDG_CONFIG_HOME").or_else(|| env_dir("HOME").map(|home| home.join(".config")));
        user.map(|dir| dir.join("nanocloud"))
            .into_iter()
            .chain([PathBuf::from("/etc/nanocloud")])
            .collect()
    };
    dirs.into_iter().map(|dir| dir.join(FILE_NAME)).collect()
}

/// Parses the `KEY='value'` lines of the record in `file`.
pub fn parse(file: &Path, text: &str) -> Result<InstallRecord, RecordError> {
    let get = |key: &str| {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#'))
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(unquote)
            .filter(|value| !value.is_empty())
    };

    let data_dir = PathBuf::from(get("DATA_DIR").ok_or_else(|| RecordError::Missing {
        file: file.to_owned(),
        key: "DATA_DIR",
    })?);
    if !data_dir.is_absolute() {
        return Err(RecordError::Relative {
            file: file.to_owned(),
            dir: data_dir,
        });
    }

    let kind = match get("SERVICE_KIND").as_deref() {
        Some("systemd_system") => Some(ServiceKind::SystemdSystem),
        Some("systemd_user") => Some(ServiceKind::SystemdUser),
        Some("launchd") => Some(ServiceKind::Launchd),
        Some("task_system" | "task_user") => Some(ServiceKind::WindowsTask),
        _ => None,
    };
    let service = kind.map(|kind| Service {
        kind,
        name: get("SERVICE_NAME").unwrap_or_else(|| "nanocloud".to_owned()),
        // Records from before SERVICE_USER: the service always ran as its
        // own user, named like the service (as uninstall.sh assumes).
        user: (kind == ServiceKind::SystemdSystem).then(|| {
            get("SERVICE_USER")
                .or_else(|| get("SERVICE_NAME"))
                .unwrap_or_else(|| "nanocloud".to_owned())
        }),
    });

    Ok(InstallRecord {
        file: file.to_owned(),
        data_dir,
        service,
    })
}

/// A shell word as the installers write it: `'value'`, where a `'` inside
/// is written `'\''`. Anything else is taken as it is.
fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    match raw
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        Some(inner) => inner.replace(r"'\''", "'"),
        None => raw.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prefixed to the fixtures' Unix paths to make them absolute here too:
    /// `/d` is relative on Windows (no drive), `C:/d` is not.
    const ROOT: &str = if cfg!(windows) { "C:" } else { "" };

    /// `ROOT` + `path`.
    fn abs(path: &str) -> PathBuf {
        PathBuf::from(format!("{ROOT}{path}"))
    }

    #[test]
    fn system_install_record_is_read() {
        let text = format!(
            "# Written by install.sh; read by the uninstaller.\n\
            MODE='system'\nVERSION='4.0.0'\nBIN_DIR='/usr/local/bin'\n\
            DATA_DIR='{ROOT}/var/lib/nanocloud'\nSTORAGE_DIR='/srv/files'\nPORT='80'\n\
            SERVICE_KIND='systemd_system'\nSERVICE_FILE='/etc/systemd/system/nanocloud.service'\n\
            SERVICE_NAME='nanocloud'\nSERVICE_USER='alice'\nSERVICE_GROUP='users'\n"
        );
        let record = parse(Path::new("/etc/nanocloud/install.env"), &text).unwrap();
        assert_eq!(record.data_dir, abs("/var/lib/nanocloud"));
        let service = record.service.unwrap();
        assert_eq!(service.kind, ServiceKind::SystemdSystem);
        assert_eq!(service.name, "nanocloud");
        assert_eq!(service.user.as_deref(), Some("alice"));
    }

    #[test]
    fn windows_install_record_is_read() {
        let text = "# Written by install.ps1; read by the uninstaller.\r\nMODE='user'\r\n\
            DATA_DIR='C:\\Users\\Al\\AppData\\Local\\NanoCloud\\data'\r\n\
            SERVICE_KIND='task_user'\r\nSERVICE_NAME='NanoCloud'\r\n";
        let record = parse(Path::new("install.env"), text);
        // A Windows path is absolute only on Windows.
        if cfg!(windows) {
            let record = record.unwrap();
            assert_eq!(
                record.data_dir,
                Path::new(r"C:\Users\Al\AppData\Local\NanoCloud\data")
            );
            let service = record.service.unwrap();
            assert_eq!(service.kind, ServiceKind::WindowsTask);
            assert_eq!(service.user, None);
        } else {
            assert!(matches!(record, Err(RecordError::Relative { .. })));
        }
    }

    #[test]
    fn records_without_a_service_or_newer_keys_are_read() {
        let text = format!("DATA_DIR='{ROOT}/d'\nSERVICE_KIND='none'\n");
        let record = parse(Path::new("r"), &text).unwrap();
        assert_eq!(record.service, None);

        // Before SERVICE_USER, the service ran as the user named like it.
        let old = format!(
            "DATA_DIR='{ROOT}/d'\nSERVICE_KIND='systemd_system'\nSERVICE_NAME='nanocloud'\n"
        );
        let service = parse(Path::new("r"), &old).unwrap().service.unwrap();
        assert_eq!(service.user.as_deref(), Some("nanocloud"));
    }

    #[test]
    fn quoted_values_are_unquoted() {
        let text = format!("DATA_DIR='{ROOT}/srv/it'\\''s here'\n");
        let record = parse(Path::new("r"), &text).unwrap();
        assert_eq!(record.data_dir, abs("/srv/it's here"));
        let text = format!("  DATA_DIR={ROOT}/plain  \n");
        let record = parse(Path::new("r"), &text).unwrap();
        assert_eq!(record.data_dir, abs("/plain"));
        // A comment does not count.
        assert!(parse(Path::new("r"), "# DATA_DIR='/x'\n").is_err());
    }

    #[test]
    fn records_without_a_usable_data_dir_are_errors() {
        assert!(matches!(
            parse(Path::new("r"), "MODE='user'\nDATA_DIR=''\n"),
            Err(RecordError::Missing {
                key: "DATA_DIR",
                ..
            })
        ));
        assert!(matches!(
            parse(Path::new("r"), "DATA_DIR='data'\n"),
            Err(RecordError::Relative { .. })
        ));
    }

    #[test]
    fn the_first_existing_record_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user/install.env");
        let system = tmp.path().join("system/install.env");
        let files = [user.clone(), system.clone()];
        assert_eq!(find_in(&files).unwrap(), None);

        std::fs::create_dir_all(system.parent().unwrap()).unwrap();
        std::fs::write(&system, format!("DATA_DIR='{ROOT}/system'\n")).unwrap();
        assert_eq!(find_in(&files).unwrap().unwrap().data_dir, abs("/system"));

        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, format!("DATA_DIR='{ROOT}/user'\n")).unwrap();
        let record = find_in(&files).unwrap().unwrap();
        assert_eq!(record.data_dir, abs("/user"));
        assert_eq!(record.file, user);
    }

    #[cfg(unix)]
    #[test]
    fn search_paths_end_with_the_system_record() {
        let paths = search_paths();
        assert_eq!(
            paths.last().unwrap(),
            Path::new("/etc/nanocloud/install.env")
        );
    }
}
