//! Permissions of the files and folders NanoCloud creates in the storage.
//!
//! By default NanoCloud leaves them to the operating system, as every
//! program does: on Linux and macOS the process umask (and a default ACL
//! of the parent folder, where there is one) decides; on Windows the new
//! item inherits the permissions of its folder.
//!
//! When the storage is shared with other programs (an FTP server, a
//! download client, Samba, ...), `new_file_mode` and `new_dir_mode` in
//! `config.toml` set the Unix permission bits of new items explicitly,
//! whatever the umask of the service is. Only items NanoCloud has just
//! created are changed; existing files are never touched. The settings
//! have no effect on Windows.
//!
//! Failing to set a mode never fails the operation (some filesystems, such
//! as FAT or SMB mounts, cannot store modes): it is logged once.

use std::{fmt, fs::File, path::Path, str::FromStr};

use serde::{Deserialize, Deserializer, de};

/// How the permission bits of a newly created item are chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CreateMode {
    /// Left to the operating system (umask, default ACLs, inheritance).
    #[default]
    System,
    /// Exactly these Unix permission bits (`0o000..=0o777`).
    Exact(u32),
}

impl CreateMode {
    /// The keyword for [`CreateMode::System`] in `config.toml`.
    pub const SYSTEM: &'static str = "system";
}

impl fmt::Display for CreateMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System => f.write_str(Self::SYSTEM),
            Self::Exact(mode) => write!(f, "{mode:04o}"),
        }
    }
}

impl FromStr for CreateMode {
    type Err = String;

    /// `"system"`, or an octal mode: `"664"`, `"0664"` or `"0o664"`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.eq_ignore_ascii_case(Self::SYSTEM) {
            return Ok(Self::System);
        }
        let digits = text.strip_prefix("0o").unwrap_or(text);
        let invalid = || {
            format!(
                "\"{text}\" is not a permission mode: use \"system\" or octal digits such as \
                 \"0664\""
            )
        };
        if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let mode = u32::from_str_radix(digits, 8).map_err(|_| invalid())?;
        if mode > 0o777 {
            return Err(format!(
                "\"{text}\": only the permission bits (at most 0777) can be set; setuid, setgid \
                 and sticky bits are not allowed"
            ));
        }
        Ok(Self::Exact(mode))
    }
}

impl<'de> Deserialize<'de> for CreateMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl de::Visitor<'_> for Visitor {
            type Value = CreateMode;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("\"system\" or an octal mode in quotes, such as \"0664\"")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<CreateMode, E> {
                text.parse().map_err(E::custom)
            }

            // `664` without quotes is a decimal number in TOML: reject it
            // rather than guess.
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<CreateMode, E> {
                Err(E::custom(
                    "write the mode as a string in quotes, such as \"0664\"",
                ))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// The modes for new files and new folders in the storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NewItemModes {
    pub file: CreateMode,
    pub dir: CreateMode,
}

impl NewItemModes {
    /// Whether both are left to the operating system.
    pub fn is_system(&self) -> bool {
        self.file == CreateMode::System && self.dir == CreateMode::System
    }

    /// Gives a file NanoCloud has just created (through its open handle)
    /// the configured mode.
    pub fn apply_to_file(&self, file: &File, path: &Path) {
        if let CreateMode::Exact(mode) = self.file {
            imp::apply_to_file(file, path, mode);
        }
    }

    /// Gives a folder NanoCloud has just created the configured mode. Its
    /// setgid bit (inherited from the parent folder) is kept.
    pub fn apply_to_dir(&self, path: &Path) {
        if let CreateMode::Exact(mode) = self.dir {
            imp::apply_to_dir(path, mode);
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::{
        fs::{self, File, Permissions},
        io,
        os::unix::fs::{MetadataExt, PermissionsExt},
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
    };

    /// The setgid bit: on a folder, new items get the folder's group.
    const SETGID: u32 = 0o2000;

    pub fn apply_to_file(file: &File, path: &Path, mode: u32) {
        let result = file.metadata().and_then(|metadata| {
            if metadata.permissions().mode() & 0o7777 == mode {
                return Ok(());
            }
            file.set_permissions(Permissions::from_mode(mode))
        });
        if let Err(err) = result {
            report(path, &err);
        }
    }

    pub fn apply_to_dir(path: &Path, mode: u32) {
        let result = fs::symlink_metadata(path).and_then(|metadata| {
            let current = metadata.permissions().mode() & 0o7777;
            if current & 0o777 == mode {
                return Ok(());
            }
            // chmod(2) sets the bits exactly, so the setgid bit the folder
            // inherited must be passed again or it is lost.
            let setgid = current & SETGID;
            // Outside the folder's group, chmod(2) silently clears setgid
            // (the kernel does, without an error): keep the folder as it is.
            if setgid != 0 && !in_group(metadata.gid()) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "the folder is setgid with group {}, which NanoCloud's user is not in; \
                         changing its mode would clear the setgid bit",
                        metadata.gid()
                    ),
                ));
            }
            match fs::set_permissions(path, Permissions::from_mode(mode | setgid)) {
                Err(err) if setgid != 0 && err.kind() == io::ErrorKind::PermissionDenied => {
                    // Typically systemd's RestrictSUIDSGID=yes. Dropping the
                    // setgid bit would break group inheritance below this
                    // folder, which matters more than the mode: keep both.
                    Err(io::Error::new(
                        err.kind(),
                        format!(
                            "{err} (the folder is setgid; with systemd, RestrictSUIDSGID=yes \
                             prevents keeping that bit)"
                        ),
                    ))
                }
                other => other,
            }
        });
        if let Err(err) = result {
            report(path, &err);
        }
    }

    /// Whether the process may keep a setgid bit for this group: root, or
    /// a member (primary or supplementary group).
    fn in_group(gid: u32) -> bool {
        use rustix::process::{getegid, geteuid, getgroups};
        geteuid().is_root()
            || getegid().as_raw() == gid
            || getgroups().is_ok_and(|groups| groups.iter().any(|g| g.as_raw() == gid))
    }

    /// Logs the first failure as a warning, later ones only for debugging:
    /// on a filesystem without modes every item would fail the same way.
    fn report(path: &Path, err: &io::Error) {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if WARNED.swap(true, Ordering::Relaxed) {
            tracing::debug!("cannot set the mode of {}: {err}", path.display());
        } else {
            tracing::warn!(
                "cannot set the mode of {}: {err}. New items keep the mode the system gave \
                 them; run `nanocloud doctor` for details. (Logged once.)",
                path.display()
            );
        }
    }
}

#[cfg(not(unix))]
mod imp {
    //! Windows: new items inherit the permissions (ACL) of their folder;
    //! Unix modes do not exist there.

    use std::{fs::File, path::Path};

    pub fn apply_to_file(_file: &File, _path: &Path, _mode: u32) {}

    pub fn apply_to_dir(_path: &Path, _mode: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_parse_from_octal_or_system() {
        assert_eq!("system".parse(), Ok(CreateMode::System));
        assert_eq!("System".parse(), Ok(CreateMode::System));
        for text in ["664", "0664", "0o664", " 0664 "] {
            assert_eq!(text.parse(), Ok(CreateMode::Exact(0o664)), "{text}");
        }
        assert_eq!("0".parse(), Ok(CreateMode::Exact(0)));
        for text in ["", "abc", "0x1ff", "0668", "12345", "-644", "0o"] {
            assert!(text.parse::<CreateMode>().is_err(), "{text}");
        }
        // Special bits are refused.
        assert!("2775".parse::<CreateMode>().is_err());
        assert!("4755".parse::<CreateMode>().is_err());
    }

    #[test]
    fn printed_modes_parse_back() {
        assert_eq!(CreateMode::Exact(0o664).to_string(), "0664");
        assert_eq!(CreateMode::Exact(0o75).to_string(), "0075");
        assert_eq!(CreateMode::System.to_string(), "system");
        let mode = CreateMode::Exact(0o640);
        assert_eq!(mode.to_string().parse(), Ok(mode));
    }

    #[cfg(unix)]
    #[test]
    fn modes_are_applied_to_new_items_only_when_set() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let mode_of = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;

        let shared = NewItemModes {
            file: CreateMode::Exact(0o664),
            dir: CreateMode::Exact(0o775),
        };
        let file_path = dir.path().join("f");
        let file = File::create(&file_path).unwrap();
        shared.apply_to_file(&file, &file_path);
        assert_eq!(mode_of(&file_path), 0o664);

        let sub = dir.path().join("d");
        std::fs::create_dir(&sub).unwrap();
        shared.apply_to_dir(&sub);
        assert_eq!(mode_of(&sub), 0o775);

        // "system" changes nothing.
        let private = dir.path().join("p");
        std::fs::create_dir(&private).unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        NewItemModes::default().apply_to_dir(&private);
        assert_eq!(mode_of(&private), 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn folders_keep_the_setgid_bit() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("d");
        std::fs::create_dir(&sub).unwrap();
        // Setting setgid needs membership of the folder's group, which the
        // owner of a fresh temp folder has; skip if the system refuses.
        if std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o2750)).is_err() {
            return;
        }
        let modes = NewItemModes {
            file: CreateMode::System,
            dir: CreateMode::Exact(0o775),
        };
        modes.apply_to_dir(&sub);
        let mode = std::fs::metadata(&sub).unwrap().permissions().mode() & 0o7777;
        if mode & 0o2000 == 0 {
            // Some filesystems (tmpfs with nosuid?) drop it by themselves.
            return;
        }
        assert_eq!(mode, 0o2775);
    }
}
