//! The audit log: security-relevant events (setup, logins, password resets,
//! changes to the shared storage, and later user and settings changes).

use std::net::IpAddr;

use rusqlite::Connection;
use serde_json::Value;

use crate::clock;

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
    UserCreated,
    FolderCreated,
    Renamed,
    Moved,
    Deleted,
    /// A file was uploaded (chunked or whole).
    Uploaded,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Setup => "setup",
            Action::LoginOk => "login.ok",
            Action::LoginFailed => "login.fail",
            Action::Logout => "logout",
            Action::PasswordReset => "password.reset",
            Action::UserCreated => "user.create",
            Action::FolderCreated => "fs.mkdir",
            Action::Renamed => "fs.rename",
            Action::Moved => "fs.move",
            Action::Deleted => "fs.delete",
            Action::Uploaded => "fs.upload",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;

    #[test]
    fn records_entries() {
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
}
