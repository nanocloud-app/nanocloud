//! Which data directory a command works on.
//!
//! Every command resolves it the same way, first match wins:
//!
//! 1. `--data <dir>`, or the `NANOCLOUD_DATA` environment variable (the
//!    systemd unit and the Docker image set it);
//! 2. the data directory in the installation record, `install.env` (see
//!    [`crate::install_record`]), so commands find an installed NanoCloud
//!    from any directory, as any user that may read it;
//! 3. `./data`, for a plain binary that was never installed.
//!
//! The location also remembers where the directory came from, for messages
//! that say why a directory was used, and the installation record, for
//! what it knows about the service.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::install_record::{self, InstallRecord, ServiceKind};

/// The data directory when nothing else names one.
const DEFAULT_DATA_DIR: &str = "data";

/// The data directory a command works on, and why.
#[derive(Debug, Clone)]
pub struct DataLocation {
    dir: PathBuf,
    source: Source,
    record: Option<InstallRecord>,
}

/// Where the data directory came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `--data` or `NANOCLOUD_DATA`.
    Given,
    /// The installation record.
    Record,
    /// The default, `./data`.
    Default,
}

impl DataLocation {
    /// Resolves the data directory from `--data`/`NANOCLOUD_DATA` (`given`)
    /// and the installation record.
    ///
    /// A record that exists but cannot be used is an error only when it
    /// decides the directory: with `--data`, it is just left out.
    pub fn resolve(given: Option<PathBuf>) -> anyhow::Result<Self> {
        Self::resolve_with(given, install_record::find())
    }

    /// [`resolve`](Self::resolve) with the result of looking for the record.
    pub fn resolve_with(
        given: Option<PathBuf>,
        record: Result<Option<InstallRecord>, install_record::RecordError>,
    ) -> anyhow::Result<Self> {
        let (dir, source, record) = match given {
            Some(dir) => (dir, Source::Given, record.ok().flatten()),
            None => match record.map_err(|err| {
                anyhow::anyhow!(
                    "{err}.\n  Pass the data directory with --data, or fix or delete that file \
                     (the installer writes it)."
                )
            })? {
                Some(record) => (record.data_dir.clone(), Source::Record, Some(record)),
                None => (PathBuf::from(DEFAULT_DATA_DIR), Source::Default, None),
            },
        };
        // Absolute paths make every message unambiguous, whatever the
        // working directory was.
        let dir = std::path::absolute(&dir)
            .with_context(|| format!("invalid data directory {}", dir.display()))?;
        Ok(Self {
            dir,
            source,
            record,
        })
    }

    /// The data directory (absolute).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn source(&self) -> Source {
        self.source
    }

    /// The installation record, when there is one (whatever decided the
    /// directory).
    pub fn record(&self) -> Option<&InstallRecord> {
        self.record.as_ref()
    }

    /// `true` if this is the data directory of the installation.
    pub fn is_installation(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(|record| crate::data_dir::same_dir(&record.data_dir, &self.dir))
    }

    /// The account the installed system-wide service runs as, when this is
    /// its data directory. Commands run as another user may not be allowed
    /// to read it.
    pub fn service_user(&self) -> Option<&str> {
        if !self.is_installation() {
            return None;
        }
        let service = self.record.as_ref()?.service.as_ref()?;
        (service.kind == ServiceKind::SystemdSystem)
            .then_some(service.user.as_deref())
            .flatten()
    }

    /// Why this directory, for messages: "(from /etc/nanocloud/install.env)".
    pub fn why(&self) -> String {
        match (&self.source, &self.record) {
            (Source::Given, _) => "(given with --data or NANOCLOUD_DATA)".to_owned(),
            (Source::Record, Some(record)) => format!("(from {})", record.file.display()),
            _ => "(the default: no --data, and no installation record)".to_owned(),
        }
    }
}

// The fixtures use Unix absolute paths ("/srv/nc"), which are not absolute on
// Windows.
#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::install_record::{RecordError, Service};

    fn record(data_dir: &str) -> InstallRecord {
        InstallRecord {
            file: PathBuf::from("/etc/nanocloud/install.env"),
            data_dir: PathBuf::from(data_dir),
            service: Some(Service {
                kind: ServiceKind::SystemdSystem,
                name: "nanocloud".to_owned(),
                user: Some("alice".to_owned()),
            }),
        }
    }

    fn broken() -> Result<Option<InstallRecord>, RecordError> {
        Err(RecordError::Missing {
            file: PathBuf::from("/etc/nanocloud/install.env"),
            key: "DATA_DIR",
        })
    }

    #[test]
    fn data_dir_priority_is_flag_then_record_then_default() {
        let given = DataLocation::resolve_with(
            Some(PathBuf::from("/srv/nc")),
            Ok(Some(record("/var/lib/nanocloud"))),
        )
        .unwrap();
        assert_eq!(given.dir(), Path::new("/srv/nc"));
        assert_eq!(given.source(), Source::Given);
        assert!(!given.is_installation());
        assert_eq!(given.service_user(), None);

        let installed =
            DataLocation::resolve_with(None, Ok(Some(record("/var/lib/nanocloud")))).unwrap();
        assert_eq!(installed.dir(), Path::new("/var/lib/nanocloud"));
        assert_eq!(installed.source(), Source::Record);
        assert_eq!(installed.service_user(), Some("alice"));
        assert!(installed.why().contains("/etc/nanocloud/install.env"));

        let plain = DataLocation::resolve_with(None, Ok(None)).unwrap();
        assert_eq!(plain.source(), Source::Default);
        assert!(plain.dir().is_absolute());
        assert!(plain.dir().ends_with("data"));
    }

    #[test]
    fn a_broken_install_record_fails_only_without_a_data_flag() {
        let err = DataLocation::resolve_with(None, broken()).unwrap_err();
        assert!(format!("{err:#}").contains("has no DATA_DIR"), "{err:#}");
        let given = DataLocation::resolve_with(Some(PathBuf::from("/srv/nc")), broken()).unwrap();
        assert_eq!(given.dir(), Path::new("/srv/nc"));
        assert!(given.record().is_none());
    }

    #[test]
    fn data_dir_matching_the_record_counts_as_the_installation() {
        let given = DataLocation::resolve_with(
            Some(PathBuf::from("/var/lib/nanocloud")),
            Ok(Some(record("/var/lib/nanocloud"))),
        )
        .unwrap();
        assert!(given.is_installation());
        assert_eq!(given.service_user(), Some("alice"));
    }
}
