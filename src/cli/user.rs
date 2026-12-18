//! `nanocloud user …` — inspect accounts from the host.

use clap::{Args, Subcommand};

use super::{location::DataLocation, open_current_db};
use crate::{
    clock,
    db::users::{self, Role, User},
};

#[derive(Debug, Args)]
pub struct UserArgs {
    #[command(subcommand)]
    pub command: UserCommand,
}

#[derive(Debug, Subcommand)]
pub enum UserCommand {
    /// List all accounts.
    List,
}

pub fn run(data: &DataLocation, args: &UserArgs) -> anyhow::Result<()> {
    match args.command {
        UserCommand::List => list(data),
    }
}

fn list(data: &DataLocation) -> anyhow::Result<()> {
    let conn = open_current_db(data)?;
    let accounts = users::list(&conn)?;
    if accounts.is_empty() {
        println!("No accounts yet. Complete the setup in the browser first.");
        return Ok(());
    }

    let width = accounts
        .iter()
        .map(|user| user.username.chars().count())
        .max()
        .unwrap_or(0)
        .max("USERNAME".len());
    println!(
        "{:<width$}  {:<5}  {:<8}  {:<20}  LAST LOGIN",
        "USERNAME", "ROLE", "STATUS", "PERMISSIONS"
    );
    for user in &accounts {
        let last_login = user
            .last_login_at
            .map_or_else(|| "never".to_owned(), clock::format_human);
        println!(
            "{:<width$}  {:<5}  {:<8}  {:<20}  {last_login}",
            user.username,
            user.role.as_str(),
            if user.disabled { "disabled" } else { "active" },
            permission_summary(user),
        );
    }
    Ok(())
}

/// `upload,rename,move,delete`, `all` for admins, `-` for none.
fn permission_summary(user: &User) -> String {
    if user.role == Role::Admin {
        return "all".into();
    }
    let perms = user.permissions;
    let names: Vec<&str> = [
        (perms.upload, "upload"),
        (perms.rename, "rename"),
        (perms.move_, "move"),
        (perms.delete, "delete"),
    ]
    .into_iter()
    .filter_map(|(granted, name)| granted.then_some(name))
    .collect();
    if names.is_empty() {
        "-".into()
    } else {
        names.join(",")
    }
}
