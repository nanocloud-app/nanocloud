//! `nanocloud update` (alias `nanocloud --update`) — the guided updater for
//! binary installs.
//!
//! ```text
//! Current version : 4.0.0 (linux-arm64, binary install at /usr/local/bin/nanocloud)
//! Latest version  : 4.1.0, released 2027-01-15
//! Release notes   : https://github.com/<owner>/nanocloud/releases/tag/v4.1.0
//! Proceed with update? [y/N] y
//! Downloading nanocloud-4.1.0-linux-arm64.tar.gz … done (9.8 MB)
//! Verifying SHA-256 … OK
//! ...
//! ```
//!
//! Every check that can fail runs before the installed binary is touched:
//! nothing changes until the new binary has been verified, unpacked and
//! seen to run. Containers are never updated in place; the command prints
//! how to pull a new image instead.
//!
//! Exit codes, for scripts: see [`codes`].

use std::{
    io::{self, BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use anyhow::Context;
use clap::Args;
use semver::Version;

use super::open_existing_db;
use crate::{
    config::{self, Config, Overrides},
    db::{backup, migrate},
    update::{
        self, UpdateError,
        github::{self, Releases},
        install::{self, Installation},
        release::{self, Release},
    },
    version::{self, InstallType},
};

/// Exit codes of `nanocloud update`. An error exits with 1, like every
/// command (see `main.rs`); the installed binary is then unchanged unless
/// the message says otherwise.
pub mod codes {
    /// Done: updated, rolled back, or already up to date.
    pub const OK: u8 = 0;
    /// `--check`: a newer version is available.
    pub const UPDATE_AVAILABLE: u8 = 3;
    /// The question was answered "no" (or could not be asked).
    pub const CANCELLED: u8 = 4;
    /// Not possible for this install (a container).
    pub const UNSUPPORTED: u8 = 5;
}

/// The systemd unit installed by `install.sh`.
const SERVICE: &str = "nanocloud";

/// At most this many lines of release notes are printed.
const NOTES_LINES: usize = 15;

#[derive(Debug, Args, Default)]
#[command(
    disable_version_flag = true,
    after_help = "Exit codes: 0 done or up to date, 1 failed, 3 update available (--check), \
                  4 cancelled, 5 not possible here (Docker)."
)]
pub struct UpdateArgs {
    /// Only report whether a newer version exists (exit code 3 if so).
    #[arg(long)]
    pub check: bool,

    /// Do not ask: update, and restart the systemd service, without questions.
    #[arg(long, short = 'y')]
    pub yes: bool,

    /// Install this version instead of the newest (older ones too), e.g. 4.0.1.
    #[arg(long, value_name = "VERSION", conflicts_with = "rollback")]
    pub version: Option<String>,

    /// Go back to the previous version (kept as `nanocloud.old` by the last update).
    #[arg(long, conflicts_with = "check")]
    pub rollback: bool,
}

pub fn run(data_dir: &Path, args: &UpdateArgs) -> anyhow::Result<ExitCode> {
    if version::install_type() == InstallType::Docker && !args.check {
        println!(
            "NanoCloud is running in a container, which is updated by pulling a new image \
             rather than with `nanocloud update`:\n{}",
            update::docker_instructions()
        );
        return Ok(ExitCode::from(codes::UNSUPPORTED));
    }

    let installation = Installation::current().context("cannot locate the installed binary")?;
    let outcome = if args.rollback {
        rollback(&installation, args)
    } else {
        update(&installation, data_dir, args)
    };
    outcome
        .map(ExitCode::from)
        .map_err(|err| explain(err, &installation, data_dir))
}

// ------------------------------------------------------------ update

fn update(installation: &Installation, data_dir: &Path, args: &UpdateArgs) -> anyhow::Result<u8> {
    let current = release::current_version();
    let platform = version::platform();
    field(
        "Current version",
        &format!(
            "{current} ({platform}, {} install at {})",
            install_kind(),
            installation.exe().display()
        ),
    );

    let releases = Releases::from_env();
    if std::env::var_os(github::RELEASES_URL_ENV).is_some() {
        field("Releases from", releases.api_url());
    }
    let requested = args.version.as_deref().map(parse_version).transpose()?;
    let release = match &requested {
        Some(version) => releases.tagged(version)?,
        None => releases.latest(!current.pre.is_empty())?,
    };

    let released = release
        .published_on()
        .map(|day| format!(", released {day}"))
        .unwrap_or_default();
    let label = if requested.is_some() {
        "Requested version"
    } else {
        "Latest version"
    };
    field(label, &format!("{}{released}", release.version));

    let same = release.version.cmp_precedence(&current).is_eq();
    if same || (requested.is_none() && !release.is_newer_than(&current)) {
        println!("NanoCloud is up to date.");
        return Ok(codes::OK);
    }
    print_notes(&release);

    if args.check {
        if version::install_type() == InstallType::Docker {
            println!(
                "To update the container:\n{}",
                update::docker_instructions()
            );
        } else {
            println!("Run `nanocloud update` to install it.");
        }
        return Ok(codes::UPDATE_AVAILABLE);
    }

    // Everything that can be checked before asking, is.
    let archive =
        release
            .archive_for(&platform)
            .ok_or_else(|| UpdateError::NoAssetForPlatform {
                version: release.version.clone(),
                platform: platform.clone(),
            })?;
    let sums_asset = release
        .checksums()
        .ok_or_else(|| UpdateError::NoChecksums(release.version.clone()))?;
    installation.check_writable()?;

    if !release.is_newer_than(&current) {
        println!(
            "Note: {} is older than the installed version. If {current} has already upgraded \
             the database, {} will refuse to start until a backup is restored (it explains how).",
            release.version, release.version
        );
    }
    if !confirm("Proceed with update?", false, args.yes)? {
        println!("Cancelled. Nothing was changed.");
        return Ok(codes::CANCELLED);
    }

    let work = WorkDir::create()?;
    let archive_path = work.path().join(&archive.name);
    download(&releases, &archive.url, &archive_path, &archive.name)?;

    step("Verifying SHA-256");
    let sums = install::parse_checksums(&releases.download_text(&sums_asset.url)?);
    let expected = sums
        .get(&archive.name)
        .ok_or_else(|| UpdateError::NoChecksumFor(archive.name.clone()))?;
    install::verify_file(&archive_path, expected)?;
    println!("OK");

    step("Checking the new binary");
    let extracted = work.path().join("nanocloud.extracted");
    install::extract_binary(&archive_path, install::binary_name(&platform), &extracted)?;
    let staged = installation.stage(&extracted, &release.version)?;
    println!("OK (it runs and reports {})", staged.version);

    backup_database(data_dir, &release.version)?;

    step("Installing");
    installation.install(staged)?;
    println!(
        "OK (previous binary kept as {})",
        installation.previous().display()
    );

    offer_restart(&release.version, args.yes)?;
    Ok(codes::OK)
}

fn print_notes(release: &Release) {
    field("Release notes", &release.url);
    let lines: Vec<&str> = release
        .notes
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    for line in lines.iter().take(NOTES_LINES) {
        println!("  {}", line.trim_end());
    }
    if lines.len() > NOTES_LINES {
        println!("  … (see the link for the rest)");
    }
}

fn download(releases: &Releases, url: &str, dest: &Path, name: &str) -> anyhow::Result<()> {
    step(&format!("Downloading {name}"));
    let (body, length) = releases.download(url)?;
    let tty = io::stdout().is_terminal();
    let mut shown = 0;
    let size = install::save_download(body, dest, |done| {
        // A percentage on a terminal; logs and pipes only get the result.
        if let (true, Some(total)) = (tty, length.filter(|&total| total > 0)) {
            let percent = done * 100 / total;
            if percent != shown {
                shown = percent;
                print!("\rDownloading {name} … {percent:>3}%");
                let _ = io::stdout().flush();
            }
        }
    })?;
    if tty && length.is_some() {
        print!("\rDownloading {name} … ");
    }
    println!("done ({})", megabytes(size));
    Ok(())
}

/// Takes the pre-update backup of the database in `data_dir` or, when there
/// is none, in the data directory of the systemd service (so that `sudo
/// nanocloud update` finds it without `--data`).
fn backup_database(data_dir: &Path, to: &Version) -> anyhow::Result<()> {
    let Some(data_dir) = database_dir(data_dir) else {
        println!(
            "No database at {}, so none was backed up. (Pass --data if it lives elsewhere; \
             NanoCloud also backs it up itself before upgrading it.)",
            config::db_file(data_dir).display()
        );
        return Ok(());
    };
    let data_dir = data_dir.as_path();
    let config = Config::load(data_dir, Overrides::default())?;
    let conn = open_existing_db(data_dir)?;
    let schema = migrate::current_version(&conn)?;
    let target = config.backups_dir();
    step(&format!("Backing up the database → {}", target.display()));
    let path = backup::pre_update_backup(
        &conn,
        &target,
        &to.to_string(),
        schema,
        config.backups_to_keep,
    )
    .context("the database backup failed, so nothing was changed")?;
    println!(
        "OK ({})",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(())
}

/// The data directory holding the database: `data_dir`, or the systemd
/// service's.
fn database_dir(data_dir: &Path) -> Option<PathBuf> {
    if config::db_file(data_dir).is_file() {
        return Some(data_dir.to_owned());
    }
    let service_dir = service_data_dir()?;
    config::db_file(&service_dir).is_file().then(|| {
        println!(
            "Data directory of the '{SERVICE}' service: {}",
            service_dir.display()
        );
        service_dir
    })
}

/// `NANOCLOUD_DATA` of the systemd service, when it is installed and sets one.
pub(super) fn service_data_dir() -> Option<PathBuf> {
    if !Path::new("/run/systemd/system").exists() {
        return None;
    }
    let output = Command::new("systemctl")
        .args(["show", "--property=Environment", "--value", SERVICE])
        .output()
        .ok()?;
    data_dir_from_environment(&String::from_utf8_lossy(&output.stdout))
}

/// Finds `NANOCLOUD_DATA` in systemd's `KEY=value KEY=value` list.
fn data_dir_from_environment(environment: &str) -> Option<PathBuf> {
    environment
        .split_whitespace()
        .find_map(|pair| pair.strip_prefix("NANOCLOUD_DATA="))
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

// ------------------------------------------------------------ rollback

fn rollback(installation: &Installation, args: &UpdateArgs) -> anyhow::Result<u8> {
    let current = release::current_version();
    let previous_path = installation.previous();
    if !previous_path.is_file() {
        return Err(UpdateError::NothingToRollBack(previous_path).into());
    }
    let previous = install::binary_version(&previous_path)?;
    println!(
        "Installed version : {current} ({})",
        installation.exe().display()
    );
    println!(
        "Previous version  : {previous} ({})",
        previous_path.display()
    );

    if !confirm(&format!("Go back to {previous}?"), false, args.yes)? {
        println!("Cancelled. Nothing was changed.");
        return Ok(codes::CANCELLED);
    }
    installation.check_writable()?;
    step("Rolling back");
    let restored = installation.rollback()?;
    println!(
        "OK ({restored} is installed; {current} is kept as {}, so running \
         `nanocloud update --rollback` again returns to it)",
        previous_path.display()
    );
    println!(
        "If {current} has upgraded the database, {restored} will refuse to start and \
         explain which backup to restore."
    );
    offer_restart(&restored, args.yes)?;
    Ok(codes::OK)
}

// ------------------------------------------------------------ restart

/// Restarts the systemd service when NanoCloud runs as one (after asking),
/// or says how to restart.
fn offer_restart(version: &Version, yes: bool) -> anyhow::Result<()> {
    if !systemd_service_active() {
        println!(
            "Restart NanoCloud to start using {version}: stop the running server and start it again."
        );
        return Ok(());
    }
    let question = format!("NanoCloud is running as systemd service '{SERVICE}'. Restart now?");
    if !confirm(&question, true, yes)? {
        println!("Restart it later with: sudo systemctl restart {SERVICE}");
        return Ok(());
    }
    step("Restarting");
    let restarted = Command::new("systemctl")
        .args(["restart", SERVICE])
        .status();
    match restarted {
        Ok(status) if status.success() => println!("OK"),
        _ => println!("failed. Restart it with: sudo systemctl restart {SERVICE}"),
    }
    Ok(())
}

/// Whether the system runs systemd and the NanoCloud service is active.
fn systemd_service_active() -> bool {
    Path::new("/run/systemd/system").exists()
        && Command::new("systemctl")
            .args(["is-active", "--quiet", SERVICE])
            .status()
            .is_ok_and(|status| status.success())
}

// ------------------------------------------------------------ helpers

/// Asks a yes/no question. `default` is the answer to a bare Enter; `yes`
/// (`--yes`) answers yes without asking. Without a terminal to ask on, the
/// answer is no.
fn confirm(question: &str, default: bool, yes: bool) -> io::Result<bool> {
    let hint = if default { "[Y/n]" } else { "[y/N]" };
    if yes {
        println!("{question} {hint} yes (--yes)");
        return Ok(true);
    }
    if !io::stdin().is_terminal() {
        println!("{question} {hint} no (no terminal to ask on; pass --yes to answer yes)");
        return Ok(false);
    }
    print!("{question} {hint} ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(match answer.trim().to_ascii_lowercase().as_str() {
        "" => default,
        "y" | "yes" => true,
        _ => false,
    })
}

/// One line of the aligned summary: `Latest version  : 4.1.0`.
fn field(label: &str, value: &str) {
    println!("{label:<15} : {value}");
}

/// Starts a line of progress (`Verifying SHA-256 … `), finished by the
/// caller's `OK`.
fn step(what: &str) {
    print!("{what} … ");
    let _ = io::stdout().flush();
}

fn parse_version(text: &str) -> anyhow::Result<Version> {
    release::parse_tag(text.trim())
        .with_context(|| format!("`{text}` is not a version number such as 4.1.0"))
}

fn install_kind() -> &'static str {
    match version::install_type() {
        InstallType::Binary => "binary",
        InstallType::Docker => "Docker",
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// Adds what to do about the common failures.
fn explain(err: anyhow::Error, installation: &Installation, data_dir: &Path) -> anyhow::Error {
    match err.downcast_ref::<UpdateError>() {
        Some(UpdateError::NotWritable(dir)) => anyhow::anyhow!(
            "{} is not writable, so the binary cannot be replaced. Nothing was changed.\n  \
             Run the update with administrator rights:\n    sudo {} update --data {}",
            dir.display(),
            installation.exe().display(),
            data_dir.display()
        ),
        Some(UpdateError::ChecksumMismatch { .. } | UpdateError::BrokenBinary { .. }) => {
            anyhow::anyhow!("{err}\n  Nothing was changed. Try again later, or report the problem.")
        }
        _ => err,
    }
}

/// A private temporary directory for the download, deleted when dropped.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create() -> io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path =
            std::env::temp_dir().join(format!("nanocloud-update-{}-{nanos}", std::process::id()));
        // `create_dir` (not `_all`) fails if the name is taken.
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_read_from_the_service_environment() {
        assert_eq!(
            data_dir_from_environment("NANOCLOUD_BIND=0.0.0.0 NANOCLOUD_DATA=/var/lib/nanocloud\n"),
            Some(PathBuf::from("/var/lib/nanocloud"))
        );
        assert_eq!(data_dir_from_environment(""), None);
        assert_eq!(data_dir_from_environment("NANOCLOUD_DATA="), None);
    }
}
