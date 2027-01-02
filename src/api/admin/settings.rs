//! `/api/v1/admin/settings`: the settings an admin can change at runtime.
//!
//! They are stored in the database (see [`crate::db::settings`]) and read
//! afresh wherever they apply, so a change takes effect with the next
//! request: no restart, no cache to invalidate.

use axum::extract::State;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    api::extract::Json,
    auth::principal::Admin,
    db::{
        audit::{self, Action, Actor, Entry},
        settings::{self, Setting},
    },
    error::{AppError, AppResult},
    net::Client,
    perms::Permissions,
    state::AppState,
};

/// Every runtime setting, as `GET` returns it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// No changes to the storage, except by admins.
    read_only: bool,
    /// Visitors without an account may browse (and do what
    /// `public_permissions` allows).
    public_enabled: bool,
    public_permissions: Permissions,
    /// Permissions a new account gets unless the admin chooses others.
    default_user_permissions: Permissions,
    /// Largest file that may be uploaded, in bytes (0 = no limit).
    upload_max_size: u64,
    /// Unfinished uploads untouched for this long are removed.
    upload_stale_hours: u64,
    /// Bytes per second for all downloads together (0 = unlimited).
    download_rate_limit: u64,
    /// Bytes per second for each download (0 = unlimited).
    download_rate_limit_per_download: u64,
    /// Audit log entries older than this are removed (0 = kept forever).
    audit_retention_days: u64,
    /// The Info dialog may ask GitHub whether a newer version exists.
    update_check: bool,
    /// Photos show a small preview in the grid view.
    thumbnails: bool,
}

impl Settings {
    fn read(conn: &Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            read_only: settings::READ_ONLY.get(conn)?,
            public_enabled: settings::PUBLIC_ENABLED.get(conn)?,
            public_permissions: settings::PUBLIC_PERMISSIONS.get(conn)?,
            default_user_permissions: settings::DEFAULT_USER_PERMISSIONS.get(conn)?,
            upload_max_size: settings::UPLOAD_MAX_SIZE.get(conn)?,
            upload_stale_hours: settings::UPLOAD_STALE_HOURS.get(conn)?,
            download_rate_limit: settings::DOWNLOAD_RATE_LIMIT.get(conn)?,
            download_rate_limit_per_download: settings::DOWNLOAD_RATE_LIMIT_PER_DOWNLOAD
                .get(conn)?,
            audit_retention_days: settings::AUDIT_RETENTION_DAYS.get(conn)?,
            update_check: settings::UPDATE_CHECK.get(conn)?,
            thumbnails: settings::THUMBNAILS.get(conn)?,
        })
    }
}

/// The body of `PATCH`: only the settings present are changed. Unknown
/// names are rejected, so a typo cannot silently do nothing.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Patch {
    #[serde(skip_serializing_if = "Option::is_none")]
    read_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_permissions: Option<Permissions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_user_permissions: Option<Permissions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upload_max_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upload_stale_hours: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    download_rate_limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    download_rate_limit_per_download: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audit_retention_days: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update_check: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnails: Option<bool>,
}

/// The audit log is kept up to 10 years (or forever, with 0).
const RETENTION_DAYS: std::ops::RangeInclusive<u64> = 0..=3650;

impl Patch {
    fn validate(&self) -> AppResult<()> {
        if let Some(hours) = self.upload_stale_hours
            && !settings::UPLOAD_STALE_HOURS_RANGE.contains(&hours)
        {
            return Err(AppError::BadRequest(format!(
                "Unfinished uploads can be kept for {} to {} hours.",
                settings::UPLOAD_STALE_HOURS_RANGE.start(),
                settings::UPLOAD_STALE_HOURS_RANGE.end()
            )));
        }
        if let Some(days) = self.audit_retention_days
            && !RETENTION_DAYS.contains(&days)
        {
            return Err(AppError::BadRequest(format!(
                "The audit log can be kept for up to {} days (0 keeps it forever).",
                RETENTION_DAYS.end()
            )));
        }
        Ok(())
    }

    fn apply(&self, conn: &Connection) -> rusqlite::Result<()> {
        /// Stores `value` in `setting` if it was given.
        fn set<T>(conn: &Connection, setting: Setting<T>, value: Option<T>) -> rusqlite::Result<()>
        where
            T: Serialize + serde::de::DeserializeOwned,
        {
            match value {
                Some(value) => setting.set(conn, &value),
                None => Ok(()),
            }
        }
        set(conn, settings::READ_ONLY, self.read_only)?;
        set(conn, settings::PUBLIC_ENABLED, self.public_enabled)?;
        set(conn, settings::PUBLIC_PERMISSIONS, self.public_permissions)?;
        set(
            conn,
            settings::DEFAULT_USER_PERMISSIONS,
            self.default_user_permissions,
        )?;
        set(conn, settings::UPLOAD_MAX_SIZE, self.upload_max_size)?;
        set(conn, settings::UPLOAD_STALE_HOURS, self.upload_stale_hours)?;
        set(
            conn,
            settings::DOWNLOAD_RATE_LIMIT,
            self.download_rate_limit,
        )?;
        set(
            conn,
            settings::DOWNLOAD_RATE_LIMIT_PER_DOWNLOAD,
            self.download_rate_limit_per_download,
        )?;
        set(
            conn,
            settings::AUDIT_RETENTION_DAYS,
            self.audit_retention_days,
        )?;
        set(conn, settings::UPDATE_CHECK, self.update_check)?;
        set(conn, settings::THUMBNAILS, self.thumbnails)
    }
}

/// `GET /api/v1/admin/settings`
pub async fn get(State(state): State<AppState>, _: Admin) -> AppResult<axum::Json<Settings>> {
    Ok(axum::Json(state.db.read(Settings::read).await?))
}

/// `PATCH /api/v1/admin/settings`: changes the settings present and
/// returns all of them.
pub async fn update(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Json(patch): Json<Patch>,
) -> AppResult<axum::Json<Settings>> {
    patch.validate()?;
    let thumbnails_off = patch.thumbnails == Some(false);
    let upload_expiry_changed = patch.upload_stale_hours.is_some();
    let settings = state
        .db
        .write(move |tx| -> AppResult<Settings> {
            let admin = admin.recheck(tx)?;
            patch.apply(tx)?;
            let detail = serde_json::to_value(&patch)
                .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
            audit::record(
                tx,
                &Entry::new(Actor::of(&admin), Action::SettingsChanged)
                    .ip(client.ip)
                    .detail(detail),
            )?;
            Ok(Settings::read(tx)?)
        })
        .await?;
    // Waiting requests are answered and the helper ends now, not later.
    if thumbnails_off {
        state.thumbnails.switch_off().await;
    }
    // The janitor's schedule follows this setting.
    if upload_expiry_changed {
        state.janitor.reschedule();
    }
    Ok(axum::Json(settings))
}
