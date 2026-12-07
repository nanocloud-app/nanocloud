//! `nanocloud import-v3-config <local.php>` — carries the settings of a
//! NanoCloud v3 installation over (MG-7).
//!
//! The file is read, never run (see [`crate::v3_config`]). The storage
//! folder goes into `config.toml`, everything else into the runtime
//! settings that the admin console also edits. The command prints what
//! became of every line, and `--dry-run` prints just that.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use clap::Args;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;

use super::open_current_db;
use crate::{
    config::{self, CONFIG_FILE_NAME},
    db::{
        audit::{self, Action, Actor, Entry},
        settings,
    },
    perms::Permissions,
    v3_config::{self, Import, Outcome},
};

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The v3 settings file: `config/local.php` in the v3 folder.
    pub file: PathBuf,

    /// Only show what would be imported; change nothing.
    #[arg(long)]
    pub dry_run: bool,
}

pub fn run(data_dir: &Path, args: &ImportArgs) -> anyhow::Result<()> {
    // `__DIR__` must be absolute for the paths built from it to be.
    let file = std::path::absolute(&args.file).unwrap_or_else(|_| args.file.clone());
    let source =
        fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
    let folder = file.parent().unwrap_or(Path::new("/"));
    let import = v3_config::plan(&v3_config::parse(&source, folder));

    print_report(&file, &import);
    if import.storage_dir.is_none() {
        print_default_storage_hint(folder);
    }
    if !import.changes_anything() {
        println!("Nothing to import.");
        return Ok(());
    }
    if args.dry_run {
        println!("Dry run: nothing was changed.");
        return Ok(());
    }

    // Opening the database first also checks that `--data` is right before
    // anything is written.
    let mut conn = open_current_db(data_dir)?;
    if import.settings_change_anything() {
        save_settings(&mut conn, &import, &file)?;
    }
    if let Some(storage_dir) = &import.storage_dir {
        set_storage_dir(data_dir, storage_dir)?;
        if !storage_dir.is_dir() {
            println!(
                "Note: {} does not exist (yet). NanoCloud creates it on start.",
                storage_dir.display()
            );
        }
    }
    println!("Imported. Restart NanoCloud to apply the changes.");
    Ok(())
}

/// Prints one entry per line of the v3 file.
fn print_report(file: &Path, import: &Import) {
    println!("{}:", file.display());
    if import.report.is_empty() {
        println!("  no settings (every line is commented out)");
    }
    for line in &import.report {
        let (mark, text) = match &line.outcome {
            Outcome::Imported(text) => ("→", text),
            Outcome::NotNeeded(text) => ("–", text),
            Outcome::Skipped(text) => ("!", text),
        };
        println!("  line {}: {}", line.line, line.v3);
        println!("    {mark} {text}");
    }
    println!();
}

/// Without `$STORAGE_ROOT`, v3 used `storage/` in its own folder (one up
/// from `config/`). Nothing is changed for that: the file may be a copy
/// away from its v3 folder, so the path is only a likely guess.
fn print_default_storage_hint(config_folder: &Path) {
    let Some(v3_folder) = config_folder.parent() else {
        return;
    };
    let storage = v3_folder.join("storage");
    println!("The file does not set $STORAGE_ROOT, so v3 kept the files in its own");
    println!("storage folder: {}", storage.display());
    if let Some(path) = storage.to_str() {
        println!("To serve them, add to config.toml (and restart):");
        println!("  storage_dir = {}", v3_config::toml_string(path));
    }
    println!();
}

/// Stores the runtime settings in one transaction, with an audit entry.
fn save_settings(conn: &mut Connection, import: &Import, file: &Path) -> anyhow::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(read_only) = import.read_only {
        settings::READ_ONLY.set(&tx, &read_only)?;
    }
    if let Some(limit) = import.download_rate_limit_per_download {
        settings::DOWNLOAD_RATE_LIMIT_PER_DOWNLOAD.set(&tx, &limit)?;
    }
    if let Some(hours) = import.upload_stale_hours {
        settings::UPLOAD_STALE_HOURS.set(&tx, &hours)?;
    }
    if import.disabled != Permissions::NONE {
        for setting in [
            settings::DEFAULT_USER_PERMISSIONS,
            settings::PUBLIC_PERMISSIONS,
        ] {
            let allowed = setting.get(&tx)?;
            setting.set(&tx, &without(allowed, import.disabled))?;
        }
    }
    audit::record(
        &tx,
        &Entry::new(Actor::Cli, Action::SettingsChanged).detail(json!({
            "importedFrom": file.display().to_string(),
            "readOnly": import.read_only,
            "downloadRateLimitPerDownload": import.download_rate_limit_per_download,
            "uploadStaleHours": import.upload_stale_hours,
            "disabled": import.disabled,
        })),
    )?;
    tx.commit()?;
    Ok(())
}

/// `allowed`, minus every permission set in `removed`.
fn without(allowed: Permissions, removed: Permissions) -> Permissions {
    Permissions {
        upload: allowed.upload && !removed.upload,
        rename: allowed.rename && !removed.rename,
        move_: allowed.move_ && !removed.move_,
        delete: allowed.delete && !removed.delete,
    }
}

/// Sets `storage_dir` in `config.toml`, keeping the rest of the file (and
/// its comments) as it is.
fn set_storage_dir(data_dir: &Path, storage_dir: &Path) -> anyhow::Result<()> {
    let path = data_dir.join(CONFIG_FILE_NAME);
    config::write_template_if_missing(data_dir)
        .with_context(|| format!("cannot create {}", path.display()))?;
    let text =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;

    let Some(storage) = storage_dir.to_str() else {
        bail!(
            "{} is not valid UTF-8, which config.toml cannot hold; set storage_dir by hand",
            storage_dir.display()
        );
    };
    let updated = with_storage_dir(&text, storage);

    // Never leave a broken file behind: check it before replacing the old.
    let table: toml::Table = updated.parse().with_context(|| {
        format!(
            "{} could not be updated; set storage_dir by hand",
            path.display()
        )
    })?;
    if table.get("storage_dir").and_then(|value| value.as_str()) != Some(storage) {
        bail!(
            "{} could not be updated; set storage_dir by hand",
            path.display()
        );
    }
    replace_file(&path, &updated).with_context(|| format!("cannot write {}", path.display()))
}

/// `text` (a config.toml) with `storage_dir` set to `storage`: an active
/// `storage_dir = …` line is replaced; otherwise the line goes below the
/// template's commented-out one, or at the top.
fn with_storage_dir(text: &str, storage: &str) -> String {
    let setting = format!("storage_dir = {}", v3_config::toml_string(storage));
    let key_of = |line: &str| {
        line.split('=')
            .next()
            .map(|key| key.trim().to_owned())
            .filter(|_| line.contains('='))
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();

    if let Some(active) = lines
        .iter()
        .position(|line| key_of(line).as_deref() == Some("storage_dir"))
    {
        lines[active] = setting;
    } else if let Some(commented) = lines.iter().position(|line| {
        line.trim_start()
            .strip_prefix('#')
            .and_then(key_of)
            .as_deref()
            == Some("storage_dir")
    }) {
        lines.insert(commented + 1, setting);
    } else {
        // Top-level keys must come before any `[table]`.
        lines.insert(0, setting);
    }
    let mut updated = lines.join("\n");
    updated.push('\n');
    updated
}

/// Replaces `path` with `content` atomically (write a sibling, rename).
///
/// The new file keeps the old one's permissions and, where possible, its
/// owner: the command is often run with `sudo`, and a config file that
/// suddenly belongs to root (with root's umask) might no longer be
/// readable by the service user.
fn replace_file(path: &Path, content: &str) -> std::io::Result<()> {
    let old = fs::metadata(path)?;
    let temp = path.with_extension("toml.new");
    let mut file = fs::File::create(&temp)?;
    file.write_all(content.as_bytes())?;
    file.set_permissions(old.permissions())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Only root may give a file away; for anyone else the owner is
        // already right (they own the file they just created).
        let _ = std::os::unix::fs::fchown(&file, Some(old.uid()), Some(old.gid()));
    }
    file.sync_all()?;
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_dir_goes_below_the_template_line() {
        let text = "# storage\n# storage_dir = \"storage\"\n\n# port = 8080\n";
        assert_eq!(
            with_storage_dir(text, "/srv/files"),
            "# storage\n# storage_dir = \"storage\"\nstorage_dir = \"/srv/files\"\n\n# port = 8080\n"
        );
    }

    #[test]
    fn an_active_storage_dir_is_replaced() {
        let text = "port = 9000\nstorage_dir   = \"old\" # mine\n";
        assert_eq!(
            with_storage_dir(text, "/new"),
            "port = 9000\nstorage_dir = \"/new\"\n"
        );
    }

    #[test]
    fn without_the_template_line_it_goes_first() {
        let text = "port = 9000\n[section]\nstorage_dir_other = 1";
        assert_eq!(
            with_storage_dir(text, "/new"),
            "storage_dir = \"/new\"\nport = 9000\n[section]\nstorage_dir_other = 1\n"
        );
    }

    #[test]
    fn the_real_template_gets_the_setting() {
        let dir = tempfile::tempdir().unwrap();
        set_storage_dir(dir.path(), Path::new("/srv/it's \"here\"")).unwrap();
        let config = config::Config::load(dir.path(), config::Overrides::default()).unwrap();
        assert_eq!(config.storage_dir, Path::new("/srv/it's \"here\""));
        let text = fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(
            text.contains("# storage_dir = \"storage\""),
            "comments kept"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_config_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        fs::write(&path, "port = 9000\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        set_storage_dir(dir.path(), Path::new("/srv/files")).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    #[test]
    fn permissions_are_only_ever_removed() {
        let removed = Permissions {
            upload: true,
            delete: true,
            ..Permissions::NONE
        };
        assert_eq!(
            without(Permissions::ALL, removed),
            Permissions {
                rename: true,
                move_: true,
                ..Permissions::NONE
            }
        );
        assert_eq!(without(Permissions::NONE, removed), Permissions::NONE);
    }
}
