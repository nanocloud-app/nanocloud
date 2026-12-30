//! The zip archive: writing a backup, and opening one with every check
//! that does not need to unpack it.
//!
//! A backup holds `manifest.json` and the files it lists, nothing else.
//! Entry names are fixed (the names of the files in the data directory),
//! so no name from an archive ever becomes a path.

use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use time::OffsetDateTime;
use zip::{
    CompressionMethod, DateTime, ZipArchive, ZipWriter, result::ZipError, write::SimpleFileOptions,
};

use super::{
    BackupError, TempPath,
    manifest::{self, FileEntry, Manifest},
};
use crate::{clock, config, hash};

pub const MANIFEST: &str = "manifest.json";
pub const DATABASE: &str = config::DB_FILE_NAME;
pub const CONFIG: &str = config::CONFIG_FILE_NAME;

/// The files a backup may contain besides the manifest.
const CONTENT: [&str; 2] = [DATABASE, CONFIG];

/// Largest manifest accepted (a real one is well under 2 KiB).
const MAX_MANIFEST_SIZE: u64 = 64 * 1024;

/// A backup being written. Dropping it before [`finish`](Self::finish)
/// deletes the incomplete file.
pub(super) struct Writer {
    // Declared before `path`: the archive is closed before it is deleted
    // (Windows cannot delete an open file).
    zip: ZipWriter<File>,
    options: SimpleFileOptions,
    files: Vec<FileEntry>,
    path: TempPath,
}

impl Writer {
    /// Starts an archive at `path`, which must not exist. On Unix only its
    /// owner may read it: it holds password hashes and the audit log.
    pub fn create(path: &Path) -> Result<Self, BackupError> {
        let mut open = File::options();
        open.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let file = open.open(path).map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists => BackupError::TargetExists(path.to_path_buf()),
            _ => err.into(),
        })?;

        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o600)
            .last_modified_time(zip_time(clock::now_unix()));
        Ok(Self {
            zip: ZipWriter::new(file),
            options,
            files: Vec::new(),
            path: TempPath::new(path.to_path_buf()),
        })
    }

    /// Adds the content of `file` as the entry `name`.
    pub fn add(&mut self, name: &str, mut file: File) -> Result<(), BackupError> {
        // Zip64 only where needed, so every unzip tool can read small backups.
        let large = file.metadata()?.len() >= u64::from(u32::MAX);
        self.zip
            .start_file(name, self.options.large_file(large))
            .map_err(zip_write_error)?;
        let (size, sha256) = hash::copy_sha256(&mut file, &mut self.zip)?;
        self.files.push(FileEntry {
            name: name.to_owned(),
            size,
            sha256: hash::to_hex(&sha256),
        });
        Ok(())
    }

    /// Writes the manifest, listing the files added, and completes the
    /// archive on disk. Returns the manifest.
    pub fn finish(mut self, mut manifest: Manifest) -> Result<Manifest, BackupError> {
        manifest.files = std::mem::take(&mut self.files);
        self.zip
            .start_file(MANIFEST, self.options)
            .map_err(zip_write_error)?;
        serde_json::to_writer_pretty(&mut self.zip, &manifest).map_err(io::Error::from)?;
        self.zip.finish().map_err(zip_write_error)?.sync_all()?;
        self.path.keep();
        Ok(manifest)
    }
}

/// A backup archive, opened and checked: it has a manifest this version
/// can read, and exactly the files that manifest lists, at the sizes it
/// lists. Their checksums are checked when they are unpacked.
pub struct Archive {
    zip: ZipArchive<File>,
    manifest: Manifest,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self, BackupError> {
        let not_a_backup = |reason: String| BackupError::NotABackup {
            path: path.to_path_buf(),
            reason,
        };
        let mut zip = ZipArchive::new(File::open(path)?).map_err(|err| match err {
            ZipError::Io(err) => BackupError::Io(err),
            other => not_a_backup(format!("not a zip file: {other}")),
        })?;

        let text = read_manifest(&mut zip).map_err(not_a_backup)?;
        let manifest = parse_manifest(&text, path)?;
        check_entries(&mut zip, &manifest).map_err(not_a_backup)?;
        Ok(Self { zip, manifest })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Unpacks the file `name` to `dest`, which must not exist, and checks
    /// its size and checksum. Nothing is left at `dest` if that fails.
    pub fn extract(&mut self, name: &str, dest: &Path) -> Result<(), BackupError> {
        let damaged = || BackupError::Damaged {
            name: name.to_owned(),
        };
        let expected = self.manifest.file(name).ok_or_else(damaged)?.clone();
        let entry = self.zip.by_name(name).map_err(|_| damaged())?;

        let out = File::options().write(true).create_new(true).open(dest)?;
        let mut path = TempPath::new(dest.to_path_buf());
        // One byte more than expected shows an entry that is too long.
        let (size, sha256) =
            hash::copy_sha256(entry.take(expected.size + 1), &out).map_err(|err| {
                match err.kind() {
                    // The zip reader's own CRC and decompression errors.
                    io::ErrorKind::InvalidData => damaged(),
                    _ => err.into(),
                }
            })?;
        if size != expected.size || hash::to_hex(&sha256) != expected.sha256 {
            return Err(damaged());
        }
        out.sync_all()?;
        path.keep();
        Ok(())
    }
}

fn read_manifest(zip: &mut ZipArchive<File>) -> Result<Vec<u8>, String> {
    let entry = zip
        .by_name(MANIFEST)
        .map_err(|_| format!("it has no {MANIFEST}"))?;
    let mut text = Vec::new();
    entry
        .take(MAX_MANIFEST_SIZE + 1)
        .read_to_end(&mut text)
        .map_err(|err| format!("cannot read {MANIFEST}: {err}"))?;
    if text.len() as u64 > MAX_MANIFEST_SIZE {
        return Err(format!("{MANIFEST} is too large"));
    }
    Ok(text)
}

/// Reads the format first, so a backup in a newer format is reported as
/// such rather than as a manifest that does not parse.
fn parse_manifest(text: &[u8], path: &Path) -> Result<Manifest, BackupError> {
    #[derive(serde::Deserialize)]
    struct Header {
        format: u32,
        version: String,
    }

    let invalid = |err: serde_json::Error| BackupError::NotABackup {
        path: path.to_path_buf(),
        reason: format!("invalid {MANIFEST}: {err}"),
    };
    let header: Header = serde_json::from_slice(text).map_err(invalid)?;
    if header.format > manifest::FORMAT {
        return Err(BackupError::NewerFormat {
            path: path.to_path_buf(),
            version: header.version,
            format: header.format,
        });
    }
    serde_json::from_slice(text).map_err(invalid)
}

/// The archive holds exactly the manifest and the files it lists, the
/// database among them, at the listed sizes.
fn check_entries(zip: &mut ZipArchive<File>, manifest: &Manifest) -> Result<(), String> {
    for (index, file) in manifest.files.iter().enumerate() {
        if !CONTENT.contains(&file.name.as_str()) {
            return Err(format!("unexpected file {:?} in {MANIFEST}", file.name));
        }
        if manifest.files[..index].iter().any(|f| f.name == file.name) {
            return Err(format!("{} is listed twice in {MANIFEST}", file.name));
        }
    }
    if manifest.file(DATABASE).is_none() {
        return Err(format!("it has no {DATABASE}"));
    }

    let mut found = 0;
    for index in 0..zip.len() {
        // Raw: only the header is read, nothing is decompressed.
        let entry = zip.by_index_raw(index).map_err(|err| err.to_string())?;
        let name = entry.name().map_err(|err| err.to_string())?.into_owned();
        if name == MANIFEST {
            continue;
        }
        let Some(listed) = manifest.file(&name) else {
            return Err(format!("unexpected entry {name:?}"));
        };
        if !entry.is_file() || entry.encrypted() || entry.size() != listed.size {
            return Err(format!("entry {name:?} does not match {MANIFEST}"));
        }
        found += 1;
    }
    if found != manifest.files.len() {
        return Err(format!("files listed in {MANIFEST} are missing"));
    }
    Ok(())
}

fn zip_write_error(err: ZipError) -> BackupError {
    match err {
        ZipError::Io(err) => BackupError::Io(err),
        other => BackupError::Io(io::Error::other(other)),
    }
}

/// A unix time as a zip timestamp (UTC: zip has no time zones).
fn zip_time(unix: i64) -> DateTime {
    OffsetDateTime::from_unix_timestamp(unix)
        .ok()
        .and_then(|t| {
            DateTime::from_date_and_time(
                u16::try_from(t.year()).ok()?,
                t.month().into(),
                t.day(),
                t.hour(),
                t.minute(),
                t.second(),
            )
            .ok()
        })
        .unwrap_or_default()
}

/// Where [`super::create`] puts the database snapshot while it is copied
/// into the archive at `target`: next to it, hidden on Unix.
pub(super) fn snapshot_path(target: &Path) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!(".{name}.db-snapshot"))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::{backup::Origin, version::InstallType};

    const DB: &[u8] = b"not really a database";

    fn listed(name: &str, content: &[u8]) -> FileEntry {
        FileEntry {
            name: name.into(),
            size: content.len() as u64,
            sha256: hash::sha256_hex(content),
        }
    }

    fn manifest(files: Vec<FileEntry>) -> Manifest {
        Manifest {
            format: manifest::FORMAT,
            version: "4.1.0".into(),
            schema: 2,
            platform: "linux-arm64".into(),
            install: InstallType::Binary,
            created_at: 0,
            origin: Origin::Cli,
            data_dir: "/var/lib/nanocloud".into(),
            storage_dir: "/srv/files".into(),
            files,
        }
    }

    /// Writes a zip with exactly these entries.
    fn zip(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("backup.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        for (name, content) in entries {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn json(manifest: &Manifest) -> Vec<u8> {
        serde_json::to_vec(manifest).unwrap()
    }

    fn open_err(dir: &Path, entries: &[(&str, &[u8])]) -> String {
        let path = zip(dir, entries);
        match Archive::open(&path) {
            Ok(_) => panic!("{entries:?} was accepted"),
            Err(err) => err.to_string(),
        }
    }

    #[test]
    fn a_valid_backup_opens() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = manifest(vec![listed(DATABASE, DB)]);
        let path = zip(dir.path(), &[(DATABASE, DB), (MANIFEST, &json(&manifest))]);
        let mut archive = Archive::open(&path).unwrap();
        assert_eq!(archive.manifest(), &manifest);

        let dest = dir.path().join("out.db");
        archive.extract(DATABASE, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), DB);
        // Never over an existing file.
        assert!(archive.extract(DATABASE, &dest).is_err());
    }

    #[test]
    fn files_that_are_not_backups_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.zip");
        std::fs::write(&path, b"plain text").unwrap();
        let err = Archive::open(&path).err().unwrap().to_string();
        assert!(err.contains("not a zip file"), "{err}");

        let err = open_err(dir.path(), &[(DATABASE, DB)]);
        assert!(err.contains("has no manifest.json"), "{err}");

        let err = open_err(dir.path(), &[(DATABASE, DB), (MANIFEST, b"{}")]);
        assert!(err.contains("invalid manifest.json"), "{err}");
    }

    #[test]
    fn unlisted_files_in_a_backup_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let good = json(&manifest(vec![listed(DATABASE, DB)]));

        // An entry the manifest does not list, e.g. a path-traversal attempt.
        let err = open_err(
            dir.path(),
            &[(DATABASE, DB), ("../evil", b"x"), (MANIFEST, &good)],
        );
        assert!(err.contains("unexpected entry"), "{err}");

        // A file the manifest lists but that is missing.
        let err = open_err(dir.path(), &[(MANIFEST, &good)]);
        assert!(err.contains("missing"), "{err}");

        // A file the format does not know.
        let odd = json(&manifest(vec![listed(DATABASE, DB), listed("x.txt", b"x")]));
        let err = open_err(
            dir.path(),
            &[(DATABASE, DB), ("x.txt", b"x"), (MANIFEST, &odd)],
        );
        assert!(err.contains("unexpected file"), "{err}");

        // No database.
        let config = json(&manifest(vec![listed(CONFIG, b"port = 1\n")]));
        let err = open_err(dir.path(), &[(CONFIG, b"port = 1\n"), (MANIFEST, &config)]);
        assert!(err.contains("has no nanocloud.db"), "{err}");

        // A size that does not match the manifest.
        let short = json(&manifest(vec![listed(DATABASE, b"short")]));
        let err = open_err(dir.path(), &[(DATABASE, DB), (MANIFEST, &short)]);
        assert!(err.contains("does not match"), "{err}");
    }

    #[test]
    fn a_newer_backup_format_is_reported_as_newer() {
        let dir = tempfile::tempdir().unwrap();
        // A future manifest that this version could not even parse.
        let future = format!(
            r#"{{"format": {}, "version": "9.0.0", "layout": "new"}}"#,
            manifest::FORMAT + 1
        );
        let path = zip(dir.path(), &[(MANIFEST, future.as_bytes())]);
        let err = Archive::open(&path).err().unwrap();
        assert!(matches!(err, BackupError::NewerFormat { .. }), "{err}");
        assert!(err.to_string().contains("NanoCloud 9.0.0"), "{err}");
    }

    #[test]
    fn damaged_content_is_not_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = listed(DATABASE, DB);
        entry.sha256 = hash::sha256_hex(b"something else");
        let path = zip(
            dir.path(),
            &[(DATABASE, DB), (MANIFEST, &json(&manifest(vec![entry])))],
        );
        let mut archive = Archive::open(&path).unwrap();

        let dest = dir.path().join("out.db");
        let err = archive.extract(DATABASE, &dest).unwrap_err();
        assert!(matches!(err, BackupError::Damaged { .. }), "{err}");
        assert!(!dest.exists());
    }

    #[test]
    fn zip_times_are_utc() {
        // 2026-12-07 10:15:00 UTC
        let time = zip_time(1_796_638_500);
        assert_eq!(
            (
                time.year(),
                time.month(),
                time.day(),
                time.hour(),
                time.minute()
            ),
            (2026, 12, 7, 10, 15)
        );
        // Before 1980, zip cannot say: the zip epoch instead.
        assert_eq!(zip_time(0), DateTime::default());
    }
}
