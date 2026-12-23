//! `nanocloud restore FILE` — restores a backup made with `nanocloud backup`,
//! or one of the automatic database snapshots (see [`crate::backup::restore`]).
//!
//! Runs only while NanoCloud is stopped, and checks the whole backup before
//! asking. Also works on a new, empty data directory: restore first, then
//! start NanoCloud.
//!
//! Exit codes: 0 restored (or, with `--check`, restorable), 1 error,
//! 4 cancelled.

use std::{path::PathBuf, process::ExitCode};

use clap::Args;

use super::{
    location::DataLocation,
    prompt::{self, confirm, field},
};
use crate::{
    backup::{
        BackupError, Origin,
        restore::{Options, Restore, Summary},
    },
    clock,
    config::CONFIG_FILE_NAME,
    data_dir::{self, DataDirError, DataLock},
    install_record::ServiceKind,
};

#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// The backup: a .zip made by `nanocloud backup`, or a .db snapshot
    /// from <data>/backups.
    pub file: PathBuf,

    /// Only check the backup and show what a restore would do.
    #[arg(long)]
    pub check: bool,

    /// Restore the database only and keep the current config.toml.
    #[arg(long)]
    pub keep_config: bool,

    /// Do not ask for confirmation.
    #[arg(long, short = 'y')]
    pub yes: bool,
}

pub fn run(data: &DataLocation, args: &RestoreArgs) -> anyhow::Result<ExitCode> {
    let source = std::path::absolute(&args.file).unwrap_or_else(|_| args.file.clone());
    // Taken first: a running server makes every other check pointless.
    let lock = match args.check {
        true => None,
        false => Some(lock(data)?),
    };
    let options = Options {
        keep_config: args.keep_config,
    };
    let restore =
        Restore::prepare(data.dir(), &source, options).map_err(|err| explain(err, &source))?;
    print_summary(data, &source, restore.summary(), args.keep_config);

    let Some(lock) = lock else {
        println!();
        println!("The backup can be restored. Nothing was changed.");
        return Ok(ExitCode::SUCCESS);
    };

    println!();
    let files = match restore.summary().replaces_config {
        true => format!("the database and {CONFIG_FILE_NAME}"),
        false => "the database".to_owned(),
    };
    if !confirm(
        &format!("Replace {files} in {}?", data.dir().display()),
        false,
        args.yes,
    )? {
        println!("Cancelled. Nothing was changed.");
        return Ok(ExitCode::from(prompt::CANCELLED));
    }

    let safety_backup = restore
        .apply(&lock, &Origin::Cli)
        .map_err(|err| explain(err, &source))?;
    drop(lock);

    println!("Restored {files}.");
    if let Some(path) = safety_backup {
        println!("What it replaced is backed up in {}.", path.display());
    }
    println!("Everyone has to log in again.");
    match service_command(data, "start") {
        Some(command) => println!("Start NanoCloud with: {command}"),
        None => println!("Start NanoCloud again with `nanocloud serve`."),
    }
    Ok(ExitCode::SUCCESS)
}

/// Locks the data directory, or says how to stop the server holding it.
fn lock(data: &DataLocation) -> anyhow::Result<DataLock> {
    data_dir::lock(data.dir()).map_err(|err| match err {
        DataDirError::Locked(_) => anyhow::anyhow!(
            "{err}.\n  Stop it first{}, then run the restore again.",
            service_command(data, "stop").map_or_else(String::new, |c| format!(" ({c})"))
        ),
        err => err.into(),
    })
}

fn explain(err: BackupError, source: &std::path::Path) -> anyhow::Error {
    match err {
        BackupError::BadConfig(_) => anyhow::anyhow!(
            "{err}\n  To restore only the database and keep the current {CONFIG_FILE_NAME}, \
             add --keep-config."
        ),
        BackupError::Io(_) => {
            anyhow::Error::new(err).context(format!("cannot restore {}", source.display()))
        }
        err => err.into(),
    }
}

fn print_summary(data: &DataLocation, source: &std::path::Path, summary: &Summary, keep: bool) {
    field("Backup", &source.display().to_string());
    match &summary.manifest {
        Some(m) => field(
            "Made",
            &format!(
                "{} by NanoCloud {} ({})",
                clock::format_human(m.created_at),
                m.version,
                m.platform
            ),
        ),
        None => field("Made", "unknown (a database file, without a manifest)"),
    }
    let schema = match summary.schema_from == summary.schema_to {
        true => summary.schema_to.to_string(),
        false => format!(
            "{}, upgraded to {} by the restore",
            summary.schema_from, summary.schema_to
        ),
    };
    field("Database schema", &schema);
    let config = match (summary.replaces_config, keep) {
        (true, _) => "replaced by the backup's",
        (false, true) => "kept (--keep-config)",
        (false, false) => "kept (the backup has none)",
    };
    field(CONFIG_FILE_NAME, config);
    field("Storage", &summary.storage_dir.display().to_string());
    field(
        "Restore into",
        &format!("{} {}", data.dir().display(), data.why()),
    );
    for warning in &summary.warnings {
        println!("Warning: {warning}");
    }
}

/// The command that starts or stops the installed service, when this is
/// its data directory and it is a systemd service.
fn service_command(data: &DataLocation, verb: &str) -> Option<String> {
    if !data.is_installation() {
        return None;
    }
    let service = data.record()?.service.as_ref()?;
    match service.kind {
        ServiceKind::SystemdSystem => Some(format!("sudo systemctl {verb} {}", service.name)),
        ServiceKind::SystemdUser => Some(format!("systemctl --user {verb} {}", service.name)),
        ServiceKind::Launchd | ServiceKind::WindowsTask => None,
    }
}
