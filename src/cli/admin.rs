//! `nanocloud admin …` — host-side account recovery.
//!
//! These commands work directly on the database, so they help even when
//! nobody can log in any more. They are safe while the server is running
//! (SQLite serializes the writes), including via `docker exec`.

use std::io::BufRead;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use rusqlite::{Connection, TransactionBehavior};

use super::{location::DataLocation, open_current_db};
use crate::{
    auth::{self, password, setup},
    config::{Config, Overrides},
    db::{
        audit::{self, Action, Actor, Entry},
        sessions,
        users::{self, NewUser, Role, User, UserError},
    },
    perms::Permissions,
    version,
};

#[derive(Debug, Args)]
pub struct AdminArgs {
    #[command(subcommand)]
    pub command: AdminCommand,
}

#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Set a new password for an administrator and log out all their sessions.
    ResetPassword(PasswordTarget),
    /// Create an administrator account.
    Create(CreateArgs),
    /// Print a new first-run setup link (only while no administrator exists).
    SetupToken,
}

#[derive(Debug, Args)]
pub struct PasswordTarget {
    /// The account to reset. May be omitted if there is only one administrator.
    #[arg(long)]
    pub user: Option<String>,

    /// Read the new password from the first line of standard input instead
    /// of generating a random one.
    #[arg(long)]
    pub password_stdin: bool,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Username of the new administrator.
    #[arg(long)]
    pub user: String,

    /// Read the password from the first line of standard input instead of
    /// generating a random one.
    #[arg(long)]
    pub password_stdin: bool,
}

pub fn run(data: &DataLocation, args: &AdminArgs) -> anyhow::Result<()> {
    match &args.command {
        AdminCommand::ResetPassword(target) => reset_password(data, target),
        AdminCommand::Create(create) => create_admin(data, create),
        AdminCommand::SetupToken => setup_token(data),
    }
}

fn reset_password(data: &DataLocation, args: &PasswordTarget) -> anyhow::Result<()> {
    let mut conn = open_current_db(data)?;
    let user = pick_user(&conn, args.user.as_deref())?;
    let (password, generated) = new_password(args.password_stdin)?;
    let hash = password::hash_blocking(&password)?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    users::set_password(&tx, user.id, &hash)?;
    let revoked = sessions::delete_for_user(&tx, user.id)?;
    audit::record(
        &tx,
        &Entry::new(Actor::Cli, Action::PasswordReset)
            .target(&user.username)
            .detail(serde_json::json!({ "sessionsRevoked": revoked })),
    )?;
    tx.commit()?;

    println!("Password of '{}' changed.", user.username);
    if revoked > 0 {
        println!("{revoked} active session(s) were logged out.");
    }
    if generated {
        print_generated(&password);
    }
    Ok(())
}

/// The account named by `--user`, or the only administrator.
fn pick_user(conn: &Connection, name: Option<&str>) -> anyhow::Result<User> {
    if let Some(name) = name {
        return users::find_by_name(conn, name)?
            .with_context(|| format!("there is no user '{name}' (see `nanocloud user list`)"));
    }
    let admins = users::admins(conn)?;
    match admins.as_slice() {
        [] => bail!(
            "there is no administrator yet. Complete the setup in the browser, or run \
             `nanocloud admin create --user NAME`."
        ),
        [only] => Ok(only.clone()),
        several => {
            let names: Vec<&str> = several.iter().map(|u| u.username.as_str()).collect();
            bail!(
                "there are several administrators ({}); choose one with --user NAME",
                names.join(", ")
            )
        }
    }
}

fn create_admin(data: &DataLocation, args: &CreateArgs) -> anyhow::Result<()> {
    let username = args.user.trim();
    auth::validate_username(username).map_err(anyhow::Error::msg)?;
    let mut conn = open_current_db(data)?;
    let (password, generated) = new_password(args.password_stdin)?;
    let hash = password::hash_blocking(&password)?;

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let first_admin = !users::admin_exists(&tx)?;
    let created = users::create(
        &tx,
        &NewUser {
            username,
            password_hash: &hash,
            role: Role::Admin,
            permissions: Permissions::ALL,
        },
    );
    match created {
        Ok(_) => {}
        Err(UserError::UsernameTaken) => bail!("the username '{username}' is already taken"),
        Err(UserError::Sqlite(err)) => return Err(err.into()),
    }
    if first_admin {
        // Setup is complete: the setup link must stop working.
        setup::consume(&tx)?;
    }
    audit::record(
        &tx,
        &Entry::new(Actor::Cli, Action::UserCreated)
            .target(username)
            .detail(serde_json::json!({ "role": "admin" })),
    )?;
    tx.commit()?;

    println!("Administrator '{username}' created.");
    if generated {
        print_generated(&password);
    }
    Ok(())
}

fn setup_token(data: &DataLocation) -> anyhow::Result<()> {
    let conn = open_current_db(data)?;
    let Some(token) = setup::issue_if_pending(&conn)? else {
        bail!(
            "setup is already complete. To recover access, use \
             `nanocloud admin reset-password`."
        );
    };
    let port = Config::load(data.dir(), Overrides::default())
        .map(|config| config.port)
        .unwrap_or(crate::config::DEFAULT_PORT);
    println!("Open this link to create the administrator account:");
    println!();
    let path = format!("/setup?token={token}");
    if version::install_type() == version::InstallType::Docker {
        super::serve::print_docker_url(port, &path);
    } else {
        println!("  http://<this-server>:{port}{path}");
    }
    println!();
    println!("Any earlier setup link no longer works.");
    Ok(())
}

/// The password to set, and whether it was generated (and must be shown).
fn new_password(from_stdin: bool) -> anyhow::Result<(String, bool)> {
    if !from_stdin {
        return Ok((password::generate(), true));
    }
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("cannot read the password from standard input")?;
    let password = line.trim_end_matches(['\r', '\n']).to_owned();
    password::validate_new(&password).map_err(anyhow::Error::msg)?;
    Ok((password, false))
}

fn print_generated(password: &str) {
    println!();
    println!("  New password: {password}");
    println!();
    println!("Store it somewhere safe; it is not shown again.");
}
