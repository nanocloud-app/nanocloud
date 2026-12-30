//! The audit log: security-relevant events (setup, logins, password changes,
//! user and settings changes, and changes to the shared storage).

use std::net::IpAddr;

use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

use crate::{clock, db::users::User};

/// Kinds of audited events. The string form is stored in the database and
/// shown in the admin console, so it must never change for an existing kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// The first admin was created through the setup page.
    Setup,
    LoginOk,
    LoginFailed,
    Logout,
    /// A password was reset (from the CLI or by an admin).
    PasswordReset,
    /// Users changed their own password.
    PasswordChanged,
    UserCreated,
    /// An admin changed an account's role, permissions or disabled flag.
    UserUpdated,
    UserDeleted,
    /// Sessions were ended by their user or an admin (not a logout).
    SessionsRevoked,
    /// An admin changed runtime settings.
    SettingsChanged,
    FolderCreated,
    Renamed,
    Moved,
    Deleted,
    /// A file was uploaded (chunked or whole).
    Uploaded,
    /// A backup of the database and configuration was made.
    BackupCreated,
    /// The database was restored from a backup (recorded in the restored one).
    BackupRestored,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Setup => "setup",
            Action::LoginOk => "login.ok",
            Action::LoginFailed => "login.fail",
            Action::Logout => "logout",
            Action::PasswordReset => "password.reset",
            Action::PasswordChanged => "password.change",
            Action::UserCreated => "user.create",
            Action::UserUpdated => "user.update",
            Action::UserDeleted => "user.delete",
            Action::SessionsRevoked => "session.revoke",
            Action::SettingsChanged => "settings.change",
            Action::FolderCreated => "fs.mkdir",
            Action::Renamed => "fs.rename",
            Action::Moved => "fs.move",
            Action::Deleted => "fs.delete",
            Action::Uploaded => "fs.upload",
            Action::BackupCreated => "backup.create",
            Action::BackupRestored => "backup.restore",
        }
    }
}

/// Who did it.
#[derive(Debug, Clone, Copy)]
pub enum Actor<'a> {
    /// A logged-in user.
    User { id: i64, name: &'a str },
    /// Someone not (yet) logged in, e.g. a failed login.
    Anonymous,
    /// The host's administrator, via the `nanocloud` command line.
    Cli,
    /// An account known by name only: the admin who restored a backup,
    /// whose account is in the database that was replaced.
    Named(&'a str),
}

impl<'a> Actor<'a> {
    /// The logged-in `user`.
    pub fn of(user: &'a User) -> Self {
        Actor::User {
            id: user.id,
            name: &user.username,
        }
    }
}

/// One audit log entry.
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    pub actor: Actor<'a>,
    pub action: Action,
    pub ip: Option<IpAddr>,
    /// What was acted on, e.g. a username.
    pub target: Option<&'a str>,
    pub detail: Option<Value>,
}

impl<'a> Entry<'a> {
    pub fn new(actor: Actor<'a>, action: Action) -> Self {
        Self {
            actor,
            action,
            ip: None,
            target: None,
            detail: None,
        }
    }

    pub fn ip(mut self, ip: Option<IpAddr>) -> Self {
        self.ip = ip;
        self
    }

    pub fn target(mut self, target: &'a str) -> Self {
        self.target = Some(target);
        self
    }

    pub fn detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }
}

/// Longest stored `target`; longer values (e.g. a junk username in a failed
/// login) are cut so the log cannot be bloated by a single request.
const MAX_TARGET_CHARS: usize = 128;

/// Appends an entry to the audit log.
pub fn record(conn: &Connection, entry: &Entry<'_>) -> rusqlite::Result<()> {
    let (actor_id, actor_name) = match entry.actor {
        Actor::User { id, name } => (Some(id), Some(name)),
        Actor::Anonymous => (None, None),
        Actor::Cli => (None, Some("(command line)")),
        Actor::Named(name) => (None, Some(name)),
    };
    let target: Option<String> = entry
        .target
        .map(|t| t.chars().take(MAX_TARGET_CHARS).collect());
    conn.execute(
        "INSERT INTO audit_log (ts, actor_user_id, actor_name, ip, action, target, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        (
            clock::now_unix(),
            actor_id,
            actor_name,
            entry.ip.map(|ip| ip.to_string()),
            entry.action.as_str(),
            target,
            entry.detail.as_ref().map(Value::to_string),
        ),
    )?;
    Ok(())
}

/// A stored entry, as shown in the admin console.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoggedEntry {
    pub id: i64,
    pub ts: i64,
    /// The account name at the time; `None` for anonymous visitors.
    pub actor: Option<String>,
    pub ip: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub detail: Option<Value>,
}

/// Which entries [`query`] returns.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Only entries older than this one (paging: pass the last ID seen).
    pub before: Option<i64>,
    /// Only actions starting with this, e.g. `login` or `fs.delete`.
    pub action: Option<String>,
    /// At most this many entries.
    pub limit: u32,
}

/// Entries matching `filter`, newest first.
pub fn query(conn: &Connection, filter: &Filter) -> rusqlite::Result<Vec<LoggedEntry>> {
    let mut stmt = conn.prepare(
        "SELECT id, ts, actor_name, ip, action, target, detail FROM audit_log
         WHERE (?1 IS NULL OR id < ?1)
           AND (?2 IS NULL OR action = ?2 OR action LIKE ?2 || '.%')
         ORDER BY id DESC LIMIT ?3",
    )?;
    stmt.query_map((filter.before, &filter.action, filter.limit), |row| {
        let detail: Option<String> = row.get(6)?;
        Ok(LoggedEntry {
            id: row.get(0)?,
            ts: row.get(1)?,
            actor: row.get(2)?,
            ip: row.get(3)?,
            action: row.get(4)?,
            target: row.get(5)?,
            // json_valid() is enforced by the table, so this always parses.
            detail: detail.and_then(|text| serde_json::from_str(&text).ok()),
        })
    })?
    .collect()
}

/// Deletes entries recorded before `cutoff` (unix seconds). Returns how
/// many.
pub fn prune(conn: &Connection, cutoff: i64) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM audit_log WHERE ts < ?1", [cutoff])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;

    #[test]
    fn entries_record_actor_ip_and_a_shortened_target() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);

        let junk = "x".repeat(1000);
        record(
            &conn,
            &Entry::new(Actor::Anonymous, Action::LoginFailed)
                .ip(Some("10.0.0.9".parse().unwrap()))
                .target(&junk)
                .detail(serde_json::json!({ "reason": "bad password" })),
        )
        .unwrap();
        record(
            &conn,
            &Entry::new(Actor::Cli, Action::PasswordReset).target("alice"),
        )
        .unwrap();

        type Row = (String, Option<String>, Option<String>, Option<String>);
        let rows: Vec<Row> = conn
            .prepare("SELECT action, actor_name, ip, target FROM audit_log ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows[0].0, "login.fail");
        assert_eq!(rows[0].2.as_deref(), Some("10.0.0.9"));
        assert_eq!(rows[0].3.as_ref().unwrap().len(), MAX_TARGET_CHARS);
        assert_eq!(rows[1].1.as_deref(), Some("(command line)"));
    }

    #[test]
    fn audit_queries_filter_and_paginate() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate::run_in_memory(&mut conn);
        for action in [
            Action::LoginOk,
            Action::LoginFailed,
            Action::Deleted,
            Action::LoginOk,
        ] {
            record(&conn, &Entry::new(Actor::Anonymous, action)).unwrap();
        }

        let all = query(
            &conn,
            &Filter {
                limit: 10,
                ..Filter::default()
            },
        )
        .unwrap();
        assert_eq!(all.len(), 4);
        assert!(all[0].id > all[1].id, "newest first");

        let logins = Filter {
            action: Some("login".into()),
            limit: 10,
            ..Filter::default()
        };
        assert_eq!(query(&conn, &logins).unwrap().len(), 3);
        // A prefix matches whole segments only: "log" is not "login".
        let partial = Filter {
            action: Some("log".into()),
            limit: 10,
            ..Filter::default()
        };
        assert!(query(&conn, &partial).unwrap().is_empty());

        let page = query(
            &conn,
            &Filter {
                limit: 2,
                ..Filter::default()
            },
        )
        .unwrap();
        let rest = Filter {
            before: Some(page[1].id),
            limit: 10,
            ..Filter::default()
        };
        assert_eq!(query(&conn, &rest).unwrap().len(), 2);

        conn.execute("UPDATE audit_log SET ts = 100 WHERE id <= 2", [])
            .unwrap();
        assert_eq!(prune(&conn, 101).unwrap(), 2);
        assert_eq!(
            query(
                &conn,
                &Filter {
                    limit: 10,
                    ..Filter::default()
                }
            )
            .unwrap()
            .len(),
            2
        );
    }
}
