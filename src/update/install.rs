//! Installing a downloaded release over this binary, and going back.
//!
//! The steps, each of which leaves the installed binary untouched if it
//! fails:
//!
//! 1. [`verify_file`]: the archive matches its line in `SHA256SUMS`;
//! 2. [`extract_binary`]: only the `nanocloud` executable is taken out of it
//!    (no other path in the archive is ever written);
//! 3. [`Installation::stage`]: it is copied next to the installed binary as
//!    `nanocloud.new` and must answer `--version` with the expected version,
//!    which catches a wrong or broken download before anything changes;
//! 4. [`Installation::install`]: the old binary is kept as `nanocloud.old`
//!    and the new one is renamed over it, which is atomic on Unix: the path
//!    always holds a complete executable.
//!
//! [`Installation::rollback`] swaps `nanocloud.old` and the installed binary.
//! The running process is never affected: Unix keeps executing the replaced
//! file, and Windows allows renaming a running executable.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
    thread,
    time::Duration,
};

use semver::Version;
use sha2::{Digest, Sha256};

use super::UpdateError;
use crate::hash;

/// Largest archive or executable accepted. Releases are around 10 MB; the
/// cap only stops a broken or hostile download from filling the disk.
pub const MAX_DOWNLOAD_SIZE: u64 = 256 * 1024 * 1024;

/// The checksums in a `SHA256SUMS` file, by file name.
///
/// The format is the one `sha256sum` writes: `<hex>  <name>`, or
/// `<hex> *<name>` for files hashed in binary mode.
pub fn parse_checksums(text: &str) -> HashMap<String, [u8; 32]> {
    text.lines()
        .filter_map(|line| {
            let (digest, name) = line.trim().split_once(char::is_whitespace)?;
            let name = name.trim_start();
            let name = name.strip_prefix('*').unwrap_or(name);
            Some((name.to_owned(), hash::from_hex::<32>(digest)?))
        })
        .collect()
}

/// Copies `body` to a new file at `dest`, calling `progress` with the bytes
/// written so far. Fails beyond [`MAX_DOWNLOAD_SIZE`].
pub fn save_download(
    mut body: impl Read,
    dest: &Path,
    mut progress: impl FnMut(u64),
) -> Result<u64, UpdateError> {
    let mut file = File::create_new(dest)?;
    let mut buffer = vec![0; 64 * 1024];
    let mut written = 0u64;
    loop {
        let read = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(UpdateError::Network(err.to_string())),
        };
        written += read as u64;
        if written > MAX_DOWNLOAD_SIZE {
            return Err(UpdateError::BadResponse(
                "the download is far too large".into(),
            ));
        }
        file.write_all(&buffer[..read])?;
        progress(written);
    }
    file.sync_all()?;
    Ok(written)
}

/// Checks that `file` has the SHA-256 digest `expected`.
pub fn verify_file(file: &Path, expected: &[u8; 32]) -> Result<(), UpdateError> {
    let mut hasher = Sha256::new();
    let mut input = File::open(file)?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match input.read(&mut buffer)? {
            0 => break,
            read => hasher.update(&buffer[..read]),
        }
    }
    let actual: [u8; 32] = hasher.finalize().into();
    if &actual == expected {
        Ok(())
    } else {
        Err(UpdateError::ChecksumMismatch {
            expected: hash::to_hex(expected),
            actual: hash::to_hex(&actual),
        })
    }
}

/// File name of the executable inside the archive for `platform`.
pub fn binary_name(platform: &str) -> &'static str {
    if platform.starts_with("win") {
        "nanocloud.exe"
    } else {
        "nanocloud"
    }
}

/// Writes the executable called `binary_name` from a release archive
/// (`.tar.gz` or `.zip`, by its name) to the new file `dest`.
///
/// The executable may be at the top of the archive or in a folder. Nothing
/// else is extracted, so paths in the archive cannot write anywhere else.
pub fn extract_binary(archive: &Path, binary_name: &str, dest: &Path) -> Result<(), UpdateError> {
    let name = archive
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let found = if name.ends_with(".zip") {
        extract_from_zip(archive, binary_name, dest)?
    } else {
        extract_from_tar_gz(archive, binary_name, dest)?
    };
    if found {
        Ok(())
    } else {
        Err(UpdateError::BadArchive(format!(
            "it does not contain `{binary_name}`"
        )))
    }
}

fn extract_from_tar_gz(
    archive: &Path,
    binary_name: &str,
    dest: &Path,
) -> Result<bool, UpdateError> {
    let bad = |err: io::Error| UpdateError::BadArchive(err.to_string());
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    for entry in tar.entries().map_err(bad)? {
        let entry = entry.map_err(bad)?;
        let is_binary = entry.header().entry_type().is_file()
            && entry
                .path()
                .map_err(bad)?
                .file_name()
                .is_some_and(|n| n == binary_name);
        if is_binary {
            copy_limited(entry, dest)?;
            return Ok(true);
        }
    }
    Ok(false)
}

fn extract_from_zip(archive: &Path, binary_name: &str, dest: &Path) -> Result<bool, UpdateError> {
    let bad = |err: zip::result::ZipError| UpdateError::BadArchive(err.to_string());
    let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(bad)?;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(bad)?;
        let is_binary = entry.is_file()
            && entry
                .enclosed_name()
                .is_some_and(|path| path.file_name().is_some_and(|n| n == binary_name));
        if is_binary {
            copy_limited(entry, dest)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Copies at most [`MAX_DOWNLOAD_SIZE`] bytes (a guard against archives
/// that unpack to something huge).
fn copy_limited(source: impl Read, dest: &Path) -> Result<(), UpdateError> {
    let mut out = File::create_new(dest)?;
    let copied = io::copy(&mut source.take(MAX_DOWNLOAD_SIZE + 1), &mut out)?;
    if copied > MAX_DOWNLOAD_SIZE {
        drop(out);
        let _ = fs::remove_file(dest);
        return Err(UpdateError::BadArchive(
            "the executable in it is far too large".into(),
        ));
    }
    out.sync_all()?;
    Ok(())
}

/// Runs `<binary> --version` and returns the version it reports.
pub fn binary_version(binary: &Path) -> Result<Version, UpdateError> {
    let broken = |reason: String| UpdateError::BrokenBinary {
        path: binary.to_path_buf(),
        reason,
    };
    let output = run_just_written(Command::new(binary).arg("--version"))
        .map_err(|err| broken(err.to_string()))?;
    if !output.status.success() {
        return Err(broken(format!("`--version` failed ({})", output.status)));
    }
    // clap prints `nanocloud <version>`.
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace()
        .last()
        .and_then(|word| Version::parse(word).ok())
        .ok_or_else(|| broken(format!("unexpected `--version` output {:?}", text.trim())))
}

/// Runs a program that was written moments ago.
///
/// On Linux, starting a program fails with "Text file busy" while any
/// process has it open for writing. A process started by another thread
/// just while the file was being written inherits that handle until it
/// starts its own program, which takes a moment, so the error passes.
fn run_just_written(command: &mut Command) -> io::Result<Output> {
    const ATTEMPTS: u32 = 5;
    let mut attempt = 1;
    loop {
        match command.output() {
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy && attempt < ATTEMPTS => {
                thread::sleep(Duration::from_millis(50) * attempt);
                attempt += 1;
            }
            result => return result,
        }
    }
}

/// The installed executable and the files kept next to it.
#[derive(Debug, Clone)]
pub struct Installation {
    exe: PathBuf,
}

/// A new executable copied next to the installed one ([`Installation::stage`]).
/// Deleted when dropped unless it was installed.
#[derive(Debug)]
pub struct Staged {
    path: PathBuf,
    pub version: Version,
}

impl Drop for Staged {
    fn drop(&mut self) {
        // After a successful install the file has been renamed away.
        let _ = fs::remove_file(&self.path);
    }
}

impl Installation {
    /// The executable of this process, with symbolic links resolved: a
    /// link such as `/usr/local/bin/nanocloud` keeps pointing at the
    /// updated file.
    pub fn current() -> Result<Self, UpdateError> {
        let exe = std::env::current_exe()?;
        Ok(Self::at(fs::canonicalize(&exe).unwrap_or(exe)))
    }

    /// The installation whose executable is `exe`.
    pub fn at(exe: PathBuf) -> Self {
        Self { exe }
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    /// Where the previous version is kept: `nanocloud.old`.
    pub fn previous(&self) -> PathBuf {
        self.sibling("old")
    }

    /// `<dir>/nanocloud.<tag>`, keeping `.exe` on Windows so the file can
    /// still be run.
    fn sibling(&self, tag: &str) -> PathBuf {
        let stem = self
            .exe
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("nanocloud");
        let name = match self.exe.extension().and_then(|e| e.to_str()) {
            Some(extension) => format!("{stem}.{tag}.{extension}"),
            None => format!("{stem}.{tag}"),
        };
        self.exe.with_file_name(name)
    }

    fn dir(&self) -> &Path {
        self.exe.parent().unwrap_or(Path::new("."))
    }

    /// Fails with [`UpdateError::NotWritable`] unless files can be created
    /// and renamed next to the executable.
    pub fn check_writable(&self) -> Result<(), UpdateError> {
        let probe = self.sibling("write-test");
        match File::create(&probe) {
            Ok(_) => {
                let _ = fs::remove_file(&probe);
                Ok(())
            }
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                Err(UpdateError::NotWritable(self.dir().to_path_buf()))
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Copies the extracted `binary` next to the installed one, makes it
    /// executable and checks that it runs and reports `expected`.
    pub fn stage(&self, binary: &Path, expected: &Version) -> Result<Staged, UpdateError> {
        let path = self.sibling("new");
        // Left over from an interrupted update.
        let _ = fs::remove_file(&path);
        fs::copy(binary, &path)?;
        let staged = Staged {
            path,
            version: expected.clone(),
        };
        make_executable(&staged.path)?;

        let reported = binary_version(&staged.path)?;
        if reported.cmp_precedence(expected).is_ne() {
            return Err(UpdateError::BrokenBinary {
                path: staged.path.clone(),
                reason: format!("it reports version {reported}, expected {expected}"),
            });
        }
        Ok(staged)
    }

    /// Puts the staged executable in place, keeping the current one as
    /// [`previous`](Self::previous) (replacing an older `.old`).
    pub fn install(&self, staged: Staged) -> Result<(), UpdateError> {
        replace(&self.exe, &staged.path, &self.previous())?;
        Ok(())
    }

    /// Swaps the installed executable and [`previous`](Self::previous), so
    /// rolling back twice returns to where it started. Returns the version
    /// that is now installed.
    pub fn rollback(&self) -> Result<Version, UpdateError> {
        let previous = self.previous();
        if !previous.is_file() {
            return Err(UpdateError::NothingToRollBack(previous));
        }
        let version = binary_version(&previous)?;

        // Free the `.old` name first; `replace` then moves the current
        // executable there and the previous one into place.
        let swap = self.sibling("rollback");
        let _ = fs::remove_file(&swap);
        fs::rename(&previous, &swap)?;
        if let Err(err) = replace(&self.exe, &swap, &previous) {
            let _ = fs::rename(&swap, &previous);
            return Err(err.into());
        }
        Ok(version)
    }
}

/// Moves `new` to `exe`, keeping the current `exe` as `keep`.
///
/// Unix: `exe` is copied to `keep` first, then `new` is renamed over `exe`
/// in one atomic step. Windows cannot replace a running executable, but can
/// rename it: `exe` is renamed to `keep`, then `new` to `exe`.
fn replace(exe: &Path, new: &Path, keep: &Path) -> io::Result<()> {
    if cfg!(windows) {
        if keep.exists() {
            fs::remove_file(keep)?;
        }
        fs::rename(exe, keep)?;
        if let Err(err) = fs::rename(new, exe) {
            // Put the original back rather than leave no executable.
            let _ = fs::rename(keep, exe);
            return Err(err);
        }
    } else {
        // Copied under a temporary name and renamed, so an existing `keep`
        // is replaced in one step too.
        let keep_tmp = keep.with_extension("tmp");
        fs::copy(exe, &keep_tmp)?;
        fs::rename(&keep_tmp, keep)?;
        fs::rename(new, exe)?;
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMS: &str = "\
        0000000000000000000000000000000000000000000000000000000000000001  nanocloud-99.0.0-linux-arm64.tar.gz\n\
        00000000000000000000000000000000000000000000000000000000000000FF *nanocloud-99.0.0-win-x64.zip\n\
        not-a-digest  broken.tar.gz\n\
        \n";

    #[test]
    fn reads_sha256sum_output() {
        let sums = parse_checksums(SUMS);
        assert_eq!(sums.len(), 2);
        assert_eq!(sums["nanocloud-99.0.0-linux-arm64.tar.gz"][31], 1);
        // Binary-mode marker `*` and upper-case hex.
        assert_eq!(sums["nanocloud-99.0.0-win-x64.zip"][31], 0xff);
    }

    #[test]
    fn verify_detects_a_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("archive");
        fs::write(&file, b"release").unwrap();

        verify_file(&file, &hash::sha256(b"release")).unwrap();
        assert!(matches!(
            verify_file(&file, &hash::sha256(b"tampered")),
            Err(UpdateError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn download_stops_at_the_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let endless = io::repeat(0).take(MAX_DOWNLOAD_SIZE + 1);
        let err = save_download(endless, &dir.path().join("big"), |_| {}).unwrap_err();
        assert!(matches!(err, UpdateError::BadResponse(_)), "{err}");
    }

    fn tar_gz(path: &Path, entries: &[(&str, &[u8])]) {
        let gz = flate2::write::GzEncoder::new(File::create(path).unwrap(), Default::default());
        let mut tar = tar::Builder::new(gz);
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            tar.append_data(&mut header, name, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    fn zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn extracts_only_the_executable() {
        let dir = tempfile::tempdir().unwrap();
        let entries: &[(&str, &[u8])] = &[
            ("nanocloud-99.0.0/README.md", b"readme"),
            ("nanocloud-99.0.0/nanocloud", b"new binary"),
        ];

        let archive = dir.path().join("nanocloud-99.0.0-linux-arm64.tar.gz");
        tar_gz(&archive, entries);
        let out = dir.path().join("from-tar");
        extract_binary(&archive, "nanocloud", &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"new binary");

        let archive = dir.path().join("nanocloud-99.0.0-win-x64.zip");
        zip(
            &archive,
            &[("nanocloud.exe", b"new exe"), ("LICENSE", b"MIT")],
        );
        let out = dir.path().join("from-zip");
        extract_binary(&archive, "nanocloud.exe", &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"new exe");

        // Nothing else was written.
        let mut names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names.len(), 4, "{names:?}");
    }

    #[test]
    fn archive_without_the_executable_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("nanocloud-99.0.0-linux-arm64.tar.gz");
        tar_gz(&archive, &[("nanocloud-helper", b"x")]);
        let err = extract_binary(&archive, "nanocloud", &dir.path().join("out")).unwrap_err();
        assert!(matches!(err, UpdateError::BadArchive(_)), "{err}");

        fs::write(&archive, b"not an archive").unwrap();
        assert!(extract_binary(&archive, "nanocloud", &dir.path().join("out2")).is_err());
    }

    #[test]
    fn sibling_names() {
        let unix = Installation::at(PathBuf::from("/usr/local/bin/nanocloud"));
        assert_eq!(unix.previous(), Path::new("/usr/local/bin/nanocloud.old"));
        let windows = Installation::at(PathBuf::from("C:/NanoCloud/nanocloud.exe"));
        assert_eq!(
            windows.previous(),
            Path::new("C:/NanoCloud/nanocloud.old.exe")
        );
    }

    /// A stand-in executable that reports `version`.
    #[cfg(unix)]
    fn fake_binary(path: &Path, version: &str) {
        fs::write(path, format!("#!/bin/sh\necho \"nanocloud {version}\"\n")).unwrap();
        make_executable(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn install_keeps_the_previous_version_and_rollback_swaps_back() {
        let dir = tempfile::tempdir().unwrap();
        let installation = Installation::at(dir.path().join("nanocloud"));
        fake_binary(installation.exe(), "4.0.0");
        let new = dir.path().join("extracted");
        fake_binary(&new, "99.0.0");

        let fake_new = Version::new(99, 0, 0);
        let staged = installation.stage(&new, &fake_new).unwrap();
        installation.install(staged).unwrap();
        assert_eq!(binary_version(installation.exe()).unwrap(), fake_new);
        assert_eq!(
            binary_version(&installation.previous()).unwrap(),
            Version::new(4, 0, 0)
        );
        assert!(!dir.path().join("nanocloud.new").exists());

        assert_eq!(installation.rollback().unwrap(), Version::new(4, 0, 0));
        assert_eq!(
            binary_version(installation.exe()).unwrap(),
            Version::new(4, 0, 0)
        );
        assert_eq!(binary_version(&installation.previous()).unwrap(), fake_new);

        // And forward again.
        assert_eq!(installation.rollback().unwrap(), fake_new);
        assert!(!dir.path().join("nanocloud.rollback").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_reporting_the_wrong_version_is_not_staged() {
        let dir = tempfile::tempdir().unwrap();
        let installation = Installation::at(dir.path().join("nanocloud"));
        fake_binary(installation.exe(), "4.0.0");
        let new = dir.path().join("extracted");
        fake_binary(&new, "4.0.5");

        let err = installation
            .stage(&new, &Version::new(99, 0, 0))
            .unwrap_err();
        assert!(matches!(err, UpdateError::BrokenBinary { .. }), "{err}");
        // The staged copy is cleaned up, the installed binary untouched.
        assert!(!dir.path().join("nanocloud.new").exists());
        assert_eq!(
            binary_version(installation.exe()).unwrap(),
            Version::new(4, 0, 0)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_binary_that_does_not_run_is_not_staged() {
        let dir = tempfile::tempdir().unwrap();
        let installation = Installation::at(dir.path().join("nanocloud"));
        fake_binary(installation.exe(), "4.0.0");
        let new = dir.path().join("extracted");
        // Like a download for another CPU: not something this system runs.
        fs::write(&new, b"\x7fELF garbage").unwrap();

        let err = installation
            .stage(&new, &Version::new(99, 0, 0))
            .unwrap_err();
        assert!(matches!(err, UpdateError::BrokenBinary { .. }), "{err}");
        assert!(!dir.path().join("nanocloud.new").exists());
    }

    #[test]
    fn rollback_needs_a_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let installation = Installation::at(dir.path().join("nanocloud"));
        fs::write(installation.exe(), b"x").unwrap();
        assert!(matches!(
            installation.rollback(),
            Err(UpdateError::NothingToRollBack(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn read_only_directory_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let installation = Installation::at(bin.join("nanocloud"));
        fs::write(installation.exe(), b"x").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).unwrap();

        let result = installation.check_writable();
        // Root may write anyway, in which case the check rightly passes.
        let root = File::create(bin.join("probe")).is_ok();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        if !root {
            assert!(
                matches!(result, Err(UpdateError::NotWritable(_))),
                "{result:?}"
            );
        }
    }
}
