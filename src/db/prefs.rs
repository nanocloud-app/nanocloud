//! Per-user display preferences (theme, view mode, sort order, hidden
//! items), so the interface looks the same on every device a user logs in
//! from.
//!
//! Stored as one JSON object per user in `user_prefs`. Only preferences the
//! user has chosen are stored; the rest take the frontend's defaults.
//! Visitors without an account keep theirs in the browser only.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::clock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    /// Follow the operating system's light/dark setting.
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    Grid,
    List,
}

/// The file list's sort order, as named by the frontend's sort buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortOrder {
    NameAsc,
    NameDesc,
    DateAsc,
    DateDesc,
    SizeAsc,
    SizeDesc,
}

/// A user's preferences. `None` means "not chosen" (the default applies).
///
/// The same type is the body of `PUT /me/preferences`, where it is merged
/// into what is stored: only the preferences present are changed.
/// Unknown names and values are rejected there, so the stored object only
/// ever holds valid preferences.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Preferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<Theme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_mode: Option<ViewMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<SortOrder>,
    /// Admins only: include hidden items (dot-files) in listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_hidden: Option<bool>,
}

impl Preferences {
    /// These preferences with every preference chosen in `changes` replaced.
    pub fn merged(self, changes: Preferences) -> Self {
        Self {
            theme: changes.theme.or(self.theme),
            view_mode: changes.view_mode.or(self.view_mode),
            sort: changes.sort.or(self.sort),
            show_hidden: changes.show_hidden.or(self.show_hidden),
        }
    }
}

/// The user's stored preferences (empty if they never chose any).
///
/// A stored object that no longer parses (written by a newer version
/// before a downgrade, or edited by hand) is logged and ignored: it must
/// never stop the user from loading the page.
pub fn get(conn: &Connection, user_id: i64) -> rusqlite::Result<Preferences> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT prefs FROM user_prefs WHERE user_id = ?1",
            [user_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(json) = stored else {
        return Ok(Preferences::default());
    };
    Ok(serde_json::from_str(&json).unwrap_or_else(|err| {
        tracing::warn!("ignoring unreadable preferences of user {user_id}: {err}");
        Preferences::default()
    }))
}

/// Stores the user's preferences (replacing what was stored).
pub fn set(conn: &Connection, user_id: i64, prefs: &Preferences) -> rusqlite::Result<()> {
    let json = serde_json::to_string(prefs)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    conn.execute(
        "INSERT INTO user_prefs (user_id, prefs, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (user_id) DO UPDATE SET prefs = excluded.prefs,
                                             updated_at = excluded.updated_at",
        (user_id, json, clock::now_unix()),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::{
            migrate,
            users::{self, NewUser, Role},
        },
        perms::Permissions,
    };

    fn setup() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);
        let id = users::create(
            &conn,
            &NewUser {
                username: "alice",
                password_hash: "x",
                role: Role::User,
                permissions: Permissions::default(),
            },
        )
        .unwrap();
        (conn, id)
    }

    #[test]
    fn preferences_are_saved_and_partial_updates_merged() {
        let (conn, id) = setup();
        assert_eq!(get(&conn, id).unwrap(), Preferences::default());

        let first = Preferences {
            theme: Some(Theme::Dark),
            sort: Some(SortOrder::SizeDesc),
            ..Preferences::default()
        };
        set(&conn, id, &first).unwrap();
        assert_eq!(get(&conn, id).unwrap(), first);

        let changes: Preferences = serde_json::from_str(r#"{"viewMode": "grid"}"#).unwrap();
        let merged = get(&conn, id).unwrap().merged(changes);
        assert_eq!(merged.theme, Some(Theme::Dark), "kept");
        assert_eq!(merged.view_mode, Some(ViewMode::Grid), "added");
        set(&conn, id, &merged).unwrap();
        assert_eq!(get(&conn, id).unwrap(), merged);
    }

    #[test]
    fn preferences_serialize_to_the_expected_json() {
        let prefs = Preferences {
            theme: Some(Theme::System),
            sort: Some(SortOrder::DateAsc),
            show_hidden: Some(true),
            ..Preferences::default()
        };
        assert_eq!(
            serde_json::to_string(&prefs).unwrap(),
            r#"{"theme":"system","sort":"date-asc","showHidden":true}"#
        );
        for bad in [r#"{"theme": "pink"}"#, r#"{"fontSize": 3}"#] {
            assert!(serde_json::from_str::<Preferences>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unreadable_stored_preferences_are_ignored() {
        let (conn, id) = setup();
        conn.execute(
            "INSERT INTO user_prefs (user_id, prefs, updated_at) VALUES (?1, '{\"theme\": 7}', 0)",
            [id],
        )
        .unwrap();
        assert_eq!(get(&conn, id).unwrap(), Preferences::default());
    }
}
