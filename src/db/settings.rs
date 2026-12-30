//! Typed runtime settings, stored as JSON in the `settings` table.
//!
//! Each setting is declared once as a constant with its key, type and
//! default. Code reads and writes settings only through these constants, so
//! a key is never misspelled and a missing row simply means "default":
//!
//! ```
//! # use nanocloud::db::settings;
//! # fn example(conn: &rusqlite::Connection, tx: &rusqlite::Transaction) -> rusqlite::Result<()> {
//! let read_only = settings::READ_ONLY.get(conn)?;
//! settings::READ_ONLY.set(tx, &true)?;
//! # Ok(())
//! # }
//! ```

use rusqlite::{Connection, OptionalExtension};
use serde::{Serialize, de::DeserializeOwned};

use crate::{clock, perms::Permissions};

/// A setting with a fixed key, value type and default.
#[derive(Debug, Clone, Copy)]
pub struct Setting<T> {
    pub key: &'static str,
    default: fn() -> T,
}

/// The whole storage is read-only for everyone except admins (a safety
/// switch, e.g. while a disk is being migrated).
pub const READ_ONLY: Setting<bool> = Setting::new("read_only", || false);

/// Visitors without an account may browse (and do whatever the public
/// permissions allow).
pub const PUBLIC_ENABLED: Setting<bool> = Setting::new("public_enabled", || false);

/// What public visitors may do besides browsing (only while public access
/// is enabled). Nothing by default.
pub const PUBLIC_PERMISSIONS: Setting<Permissions> =
    Setting::new("public_permissions", Permissions::default);

/// Upper limit for all downloads together, in bytes per second (0 = no
/// limit). See [`crate::stream::ratelimit`].
pub const DOWNLOAD_RATE_LIMIT: Setting<u64> = Setting::new("download_rate_limit", || 0);

/// Upper limit for each download on its own, in bytes per second (0 = no
/// limit).
pub const DOWNLOAD_RATE_LIMIT_PER_DOWNLOAD: Setting<u64> =
    Setting::new("download_rate_limit_per_download", || 0);

/// Uploads that received nothing for this many hours are cancelled by the
/// janitor and their temporary files deleted.
pub const UPLOAD_STALE_HOURS: Setting<u64> = Setting::new("upload_stale_hours", || 24);

/// Allowed values of [`UPLOAD_STALE_HOURS`]: 1 hour to 30 days.
pub const UPLOAD_STALE_HOURS_RANGE: std::ops::RangeInclusive<u64> = 1..=720;

/// Permissions given to accounts created in the admin console unless the
/// admin chooses others: uploading only.
pub const DEFAULT_USER_PERMISSIONS: Setting<Permissions> =
    Setting::new("default_user_permissions", || Permissions {
        upload: true,
        ..Permissions::NONE
    });

/// Largest file that may be uploaded, in bytes (0 = no limit besides the
/// free disk space).
pub const UPLOAD_MAX_SIZE: Setting<u64> = Setting::new("upload_max_size", || 0);

/// Audit log entries older than this many days are deleted by the janitor
/// (0 = keep them forever).
pub const AUDIT_RETENTION_DAYS: Setting<u64> = Setting::new("audit_retention_days", || 90);

/// Whether the Info dialog may ask GitHub for a newer release (the only
/// outgoing request NanoCloud ever makes, and only when asked).
pub const UPDATE_CHECK: Setting<bool> = Setting::new("update_check", || true);

/// Whether photos get thumbnails in the grid view. Making them costs some CPU
/// time, at the lowest priority (see [`crate::thumbs`]).
pub const THUMBNAILS: Setting<bool> = Setting::new("thumbnails", || true);

/// SHA-256 (hex) of the one-time token that authorizes first-run setup.
/// `None` once setup is complete. See [`crate::auth::setup`].
pub const SETUP_TOKEN_HASH: Setting<Option<String>> = Setting::new("setup_token_hash", || None);

impl<T: Serialize + DeserializeOwned> Setting<T> {
    pub const fn new(key: &'static str, default: fn() -> T) -> Self {
        Self { key, default }
    }

    /// The default value, used when the setting was never stored.
    pub fn default_value(&self) -> T {
        (self.default)()
    }

    /// Reads the setting, falling back to the default if it was never set.
    ///
    /// A stored value that no longer matches the type (for example after a
    /// downgrade, or a manual edit) is logged and treated as unset, so a bad
    /// value can never stop the server from starting.
    pub fn get(&self, conn: &Connection) -> rusqlite::Result<T> {
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [self.key],
                |row| row.get(0),
            )
            .optional()?;

        let Some(json) = stored else {
            return Ok(self.default_value());
        };
        match serde_json::from_str(&json) {
            Ok(value) => Ok(value),
            Err(err) => {
                tracing::warn!(
                    "ignoring invalid value for setting '{}' ({err}); using the default",
                    self.key
                );
                Ok(self.default_value())
            }
        }
    }

    /// Stores a new value (insert or replace).
    pub fn set(&self, conn: &Connection, value: &T) -> rusqlite::Result<()> {
        let json = serde_json::to_string(value)
            .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value,
                                             updated_at = excluded.updated_at",
            (self.key, json, clock::now_unix()),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{OpenMode, migrate, open_writer};

    fn migrated_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = open_writer(&dir.path().join("test.db"), OpenMode::Create).unwrap();
        let policy = migrate::BackupPolicy {
            dir: dir.path().join("backups"),
            keep: 1,
        };
        migrate::run(&mut conn, &policy).unwrap();
        (dir, conn)
    }

    #[test]
    fn settings_read_as_default_until_set() {
        let (_dir, conn) = migrated_db();
        assert!(!READ_ONLY.get(&conn).unwrap());

        READ_ONLY.set(&conn, &true).unwrap();
        assert!(READ_ONLY.get(&conn).unwrap());
        READ_ONLY.set(&conn, &false).unwrap();
        assert!(!READ_ONLY.get(&conn).unwrap());
    }

    #[test]
    fn a_stored_setting_of_the_wrong_type_reads_as_default() {
        let (_dir, conn) = migrated_db();
        conn.execute(
            "INSERT INTO settings (key, value, updated_at) VALUES ('public_enabled', '\"yes\"', 0)",
            [],
        )
        .unwrap();
        assert!(!PUBLIC_ENABLED.get(&conn).unwrap());
    }
}
