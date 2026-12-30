//! `nanocloud doctor` — checks that NanoCloud can work with the storage.
//!
//! Prints who the process runs as, the owner and mode of the storage
//! folder, the permissions new items will get, and every existing item the
//! process cannot work with (see [`crate::fs::access`]), with advice. It
//! only reads: nothing is changed.
//!
//! The check is made for the user running it, so run it as the service's
//! user (`sudo -u nanocloud nanocloud doctor`). Run as root, everything
//! passes, which the report points out.
//!
//! Exit codes: 0 no problem found, 1 the check itself failed, 3 problems
//! found.

use std::{path::Path, process::ExitCode};

use clap::Args;

use super::{location::DataLocation, serve::StorageArgs};
use crate::{
    config::Config,
    fs::{
        access::{self, Limits, Problem},
        modes::{CreateMode, NewItemModes},
    },
    install_record::ServiceKind,
};

/// Exit code: the check found problems.
const PROBLEMS_FOUND: u8 = 3;

/// Where to read more.
const DOCS: &str = "docs/STORAGE_PERMISSIONS.md";

#[derive(Debug, Args)]
#[command(after_help = "Exit codes: 0 no problem found, 1 the check failed, 3 problems found.")]
pub struct DoctorArgs {
    #[command(flatten)]
    pub storage: StorageArgs,

    /// Stop after checking this many items.
    #[arg(long, default_value_t = 200_000, value_name = "N")]
    pub limit: u64,

    /// List at most this many problems (all are counted).
    #[arg(long, default_value_t = 20, value_name = "N")]
    pub show: usize,

    /// Check only the storage folder and its direct items.
    #[arg(long)]
    pub top_level: bool,
}

pub fn run(data: &DataLocation, args: &DoctorArgs) -> anyhow::Result<ExitCode> {
    let config = Config::load(data.dir(), args.storage.overrides())?;
    let mut problems = 0u64;

    println!("NanoCloud doctor");
    println!();
    println!("Data directory: {} {}", data.dir().display(), data.why());
    println!("Configuration:  {}", config.config_file().display());

    section("Process");
    let running_as_root = identity::print();

    let storage = &config.storage_dir;
    problems += check_service_sandbox(data, storage);

    section("Storage");
    println!("  folder:   {}", storage.display());
    if !storage.is_dir() {
        println!("  problem:  the folder does not exist (NanoCloud creates it on its first start)");
        println!();
        println!("Result: the storage folder is missing.");
        return Ok(ExitCode::from(PROBLEMS_FOUND));
    }
    folder_details::print(storage);

    section("New items");
    print_new_items(&config.new_items, storage);

    section("Existing items");
    let limits = Limits {
        max_depth: args.top_level.then_some(0),
        max_items: args.limit.max(1),
        keep: args.show,
    };
    let scan = access::scan(storage, limits)?;
    let scope = if args.top_level {
        " (top level only)"
    } else {
        ""
    };
    let more = if scan.truncated {
        " (stopped at --limit)"
    } else {
        ""
    };
    println!("  checked:  {} items{scope}{more}", scan.checked);
    if scan.problem_count == 0 {
        println!("  result:   NanoCloud can work with every item checked");
    } else {
        problems += scan.problem_count;
        println!(
            "  result:   {} item(s) NanoCloud cannot fully work with:",
            scan.problem_count
        );
        for problem in &scan.problems {
            print_problem(problem);
        }
        if scan.problem_count > scan.problems.len() as u64 {
            println!(
                "    ... and {} more (see --show)",
                scan.problem_count - scan.problems.len() as u64
            );
        }
        print_advice(storage, running_as_root);
    }

    if running_as_root {
        println!();
        println!(
            "Note: this ran as root, for whom every item passes. Run it as the user \
             NanoCloud runs as{}.",
            data.service_user()
                .map(|user| format!(", e.g. sudo -u {user} nanocloud doctor"))
                .unwrap_or_default()
        );
    }

    println!();
    if problems == 0 {
        println!("Result: no problem found.");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("Result: {problems} problem(s) found. See {DOCS}.");
        Ok(ExitCode::from(PROBLEMS_FOUND))
    }
}

/// The systemd service's sandbox. With `ProtectSystem=strict` the service
/// may write only to the folders in `ReadWritePaths=`, and `ProtectHome=`
/// hides `/home`. `doctor` runs outside the sandbox, so the item check
/// cannot see this: a storage folder moved in `config.toml` after the
/// installation passes it, and the service still fails to start.
///
/// Prints a section only for the data directory of an installed
/// system-wide systemd service. Returns the number of problems found.
fn check_service_sandbox(data: &DataLocation, storage: &Path) -> u64 {
    let Some(service) = data
        .record()
        .and_then(|record| record.service.as_ref())
        .filter(|service| service.kind == ServiceKind::SystemdSystem && data.is_installation())
    else {
        return 0;
    };
    let Some(unit) = sandbox::read(&service.name) else {
        return 0;
    };

    section("Service");
    println!("  unit:     {} (systemd)", service.name);
    let mut problems = 0;
    if unit.protect_system == "strict" {
        let writable: Vec<String> = unit
            .read_write_paths
            .iter()
            .map(|dir| dir.display().to_string())
            .collect();
        println!("  writable: {} (ReadWritePaths=)", writable.join(" "));
        let storage_real = storage.canonicalize().ok();
        let allowed = unit.read_write_paths.iter().any(|dir| {
            storage.starts_with(dir)
                || storage_real.as_deref().is_some_and(|real| {
                    real.starts_with(dir.canonicalize().as_deref().unwrap_or(dir))
                })
        });
        if !allowed {
            problems += 1;
            println!(
                "  problem:  the storage folder is not among them, so the service cannot write to it"
            );
        }
    }
    if crate::data_dir::under_home(storage) && matches!(unit.protect_home.as_str(), "yes" | "tmpfs")
    {
        problems += 1;
        println!(
            "  problem:  ProtectHome={} hides the storage folder from the service",
            unit.protect_home
        );
    }
    if problems == 0 {
        println!("  result:   the service may write to the storage folder");
    } else {
        println!("  fix:");
        println!("{}", crate::data_dir::systemd_allow_advice(storage, "    "));
    }
    problems
}

/// The sandbox settings of the `nanocloud` systemd unit.
mod sandbox {
    use std::{path::PathBuf, process::Command};

    pub struct Unit {
        pub protect_system: String,
        pub protect_home: String,
        pub read_write_paths: Vec<PathBuf>,
    }

    /// Asks systemd for the unit's settings; `None` without the unit.
    pub fn read(name: &str) -> Option<Unit> {
        let output = Command::new("systemctl")
            .args([
                "show",
                "--property=LoadState",
                "--property=ProtectSystem",
                "--property=ProtectHome",
                "--property=ReadWritePaths",
                name,
            ])
            .output()
            .ok()?;
        parse(&String::from_utf8_lossy(&output.stdout))
    }

    /// Parses `systemctl show`'s `Key=value` lines.
    pub fn parse(text: &str) -> Option<Unit> {
        let value = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or("")
                .trim()
                .to_owned()
        };
        if value("LoadState") != "loaded" {
            return None;
        }
        Some(Unit {
            protect_system: value("ProtectSystem"),
            protect_home: value("ProtectHome"),
            // "-" (ignore if missing) and "+" (outside the root directory)
            // prefix some entries.
            read_write_paths: value("ReadWritePaths")
                .split_whitespace()
                .map(|dir| PathBuf::from(dir.trim_start_matches(['-', '+'])))
                .collect(),
        })
    }
}

#[cfg(test)]
mod sandbox_tests {
    use std::path::PathBuf;

    use super::sandbox::parse;

    #[test]
    fn sandbox_settings_are_read_from_the_systemd_unit() {
        let unit = parse(
            "ReadWritePaths=/var/lib/nanocloud -/srv/media +/mnt/x\nProtectHome=yes\n\
             ProtectSystem=strict\nLoadState=loaded\n",
        )
        .unwrap();
        assert_eq!(unit.protect_system, "strict");
        assert_eq!(unit.protect_home, "yes");
        assert_eq!(
            unit.read_write_paths,
            ["/var/lib/nanocloud", "/srv/media", "/mnt/x"].map(PathBuf::from)
        );
    }

    #[test]
    fn no_systemd_unit_means_no_sandbox_settings() {
        assert!(parse("ReadWritePaths=\nProtectSystem=no\nLoadState=not-found\n").is_none());
    }
}

fn section(title: &str) {
    println!();
    println!("{title}");
}

fn print_new_items(modes: &NewItemModes, storage: &Path) {
    if !cfg!(unix) {
        println!("  New files and folders inherit the permissions of their folder (NTFS ACLs).");
        if !modes.is_system() {
            println!("  new_file_mode and new_dir_mode are ignored on Windows.");
        }
        return;
    }
    let umask = identity::umask();
    let describe = |mode: CreateMode, full: u32, key: &str| match mode {
        CreateMode::Exact(mode) => format!("{mode:04o} ({key})"),
        CreateMode::System => match umask {
            Some(umask) => format!(
                "{:04o} (\"system\": {full:04o} minus the umask {umask:04o})",
                full & !umask
            ),
            None => "\"system\" (the umask decides)".to_owned(),
        },
    };
    println!(
        "  files:    {}",
        describe(modes.file, 0o666, "new_file_mode")
    );
    println!("  folders:  {}", describe(modes.dir, 0o777, "new_dir_mode"));
    if modes.file == CreateMode::System || modes.dir == CreateMode::System {
        if folder_details::has_default_acl(storage) == Some(true) {
            println!(
                "  note:     the storage folder has a default ACL, which replaces the umask \
                 for \"system\""
            );
        }
        if umask.is_some() {
            println!(
                "  note:     a service's umask can differ from this shell's (systemd: UMask=)"
            );
        }
    }
}

fn print_problem(problem: &Problem) {
    let path = if problem.path.as_os_str().is_empty() {
        "(the storage folder itself)".to_owned()
    } else {
        let mut path = problem.path.to_string_lossy().replace('\\', "/");
        if problem.is_dir {
            path.push('/');
        }
        path
    };
    let owner = problem
        .owner
        .map(|owner| {
            format!(
                "  [{}:{} {:04o}]",
                identity::user_name(owner.uid),
                identity::group_name(owner.gid),
                owner.mode
            )
        })
        .unwrap_or_default();
    println!("    {path}{owner}");
    println!("        {}", problem.issue.describe());
}

fn print_advice(storage: &Path, running_as_root: bool) {
    let storage = storage.display();
    // Run as the service's user, the advice can name it.
    let (user, group) = if running_as_root {
        ("<user>".to_owned(), "<group>".to_owned())
    } else {
        identity::current()
    };
    println!();
    if cfg!(unix) {
        println!("  To fix it, either");
        println!("  - share a group: NanoCloud's user ({user}) joins the group that owns the");
        println!("    files, and the folders become group-writable:");
        println!("      sudo chmod -R g+rwX {storage}   (and g+s on folders, see the docs)");
        println!("  - or give the files to NanoCloud's user, if no other program needs them:");
        println!("      sudo chown -R {user}:{group} {storage}");
    } else {
        println!("  To fix it, give NanoCloud's account Modify permission on the storage folder,");
        println!("  inherited by everything in it, e.g.:");
        println!("      icacls \"{storage}\" /grant \"{user}:(OI)(CI)M\" /T");
        println!("  and clear the read-only attribute:  attrib -R \"{storage}\\*\" /S /D");
    }
    println!("  Details and examples: {DOCS}");
}

#[cfg(unix)]
mod identity {
    //! The process's user and groups, with names where they can be found.

    use std::{collections::HashMap, ffi::CStr, sync::Mutex};

    use rustix::{
        fs::Mode,
        process::{getegid, geteuid, getgroups, umask as set_umask},
    };

    /// Prints the process identity; returns whether it is root.
    pub fn print() -> bool {
        let uid = geteuid().as_raw();
        let gid = getegid().as_raw();
        println!("  user:     {}", user_label(uid));
        println!("  group:    {}", group_label(gid));
        let mut groups: Vec<u32> = getgroups()
            .unwrap_or_default()
            .into_iter()
            .map(|g| g.as_raw())
            .filter(|&g| g != gid)
            .collect();
        groups.sort_unstable();
        groups.dedup();
        if !groups.is_empty() {
            const SHOWN: usize = 12;
            let names: Vec<String> = groups.iter().take(SHOWN).map(|&g| group_name(g)).collect();
            let more = match groups.len().saturating_sub(SHOWN) {
                0 => String::new(),
                n => format!(" and {n} more (`id` lists them)"),
            };
            println!("  also in:  {}{more}", names.join(", "));
        }
        if let Some(umask) = umask() {
            println!("  umask:    {umask:04o}");
        }
        uid == 0
    }

    /// The current umask (read by setting and restoring it; the command is
    /// single-threaded here).
    pub fn umask() -> Option<u32> {
        let old = set_umask(Mode::from_raw_mode(0o022));
        set_umask(old);
        Some(old.as_raw_mode() as u32 & 0o777)
    }

    /// The user's name, or the number when it has none.
    pub fn user_name(uid: u32) -> String {
        static NAMES: Cache = Cache::new();
        NAMES.lookup(uid, passwd_name)
    }

    /// The group's name, or the number when it has none.
    pub fn group_name(gid: u32) -> String {
        static NAMES: Cache = Cache::new();
        NAMES.lookup(gid, group_entry_name)
    }

    /// "alice (uid 1000)", or "uid 1000" without a name.
    pub fn user_label(uid: u32) -> String {
        label(user_name(uid), uid, "uid")
    }

    /// "users (gid 100)", or "gid 100" without a name.
    pub fn group_label(gid: u32) -> String {
        label(group_name(gid), gid, "gid")
    }

    /// The process's user and group, as names where they have one.
    pub fn current() -> (String, String) {
        (
            user_name(geteuid().as_raw()),
            group_name(getegid().as_raw()),
        )
    }

    fn label(name: String, id: u32, kind: &str) -> String {
        if name == id.to_string() {
            format!("{kind} {id}")
        } else {
            format!("{name} ({kind} {id})")
        }
    }

    /// Names already looked up: the problem list repeats the same owners.
    struct Cache(Mutex<Option<HashMap<u32, String>>>);

    impl Cache {
        const fn new() -> Self {
            Self(Mutex::new(None))
        }

        fn lookup(&self, id: u32, find: fn(u32) -> Option<String>) -> String {
            let mut names = self.0.lock().unwrap_or_else(|e| e.into_inner());
            names
                .get_or_insert_with(HashMap::new)
                .entry(id)
                .or_insert_with(|| find(id).unwrap_or_else(|| id.to_string()))
                .clone()
        }
    }

    /// Up to 1 MiB for one entry (groups with many members are long).
    const MAX_BUFFER: usize = 1 << 20;

    fn passwd_name(uid: u32) -> Option<String> {
        let mut buf = vec![0 as libc::c_char; 1024];
        loop {
            // SAFETY: an all-zero `passwd` is a valid value (null pointers
            // and zero ids); it is only read after a successful call.
            let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            // SAFETY: every pointer is valid for the call and `buf.len()` is
            // the buffer's real size; the strings `entry` points to live in
            // `buf`, which outlives their use below.
            let rc = unsafe {
                libc::getpwuid_r(uid, &mut entry, buf.as_mut_ptr(), buf.len(), &mut result)
            };
            if rc == libc::ERANGE && buf.len() < MAX_BUFFER {
                buf.resize(buf.len() * 4, 0);
                continue;
            }
            if rc != 0 || result.is_null() || entry.pw_name.is_null() {
                return None;
            }
            // SAFETY: on success `pw_name` is a NUL-terminated string in `buf`.
            let name = unsafe { CStr::from_ptr(entry.pw_name) };
            return Some(name.to_string_lossy().into_owned());
        }
    }

    fn group_entry_name(gid: u32) -> Option<String> {
        let mut buf = vec![0 as libc::c_char; 4096];
        loop {
            // SAFETY: as in `passwd_name`.
            let mut entry: libc::group = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::group = std::ptr::null_mut();
            // SAFETY: as in `passwd_name`.
            let rc = unsafe {
                libc::getgrgid_r(gid, &mut entry, buf.as_mut_ptr(), buf.len(), &mut result)
            };
            if rc == libc::ERANGE && buf.len() < MAX_BUFFER {
                buf.resize(buf.len() * 4, 0);
                continue;
            }
            if rc != 0 || result.is_null() || entry.gr_name.is_null() {
                return None;
            }
            // SAFETY: on success `gr_name` is a NUL-terminated string in `buf`.
            let name = unsafe { CStr::from_ptr(entry.gr_name) };
            return Some(name.to_string_lossy().into_owned());
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn user_ids_are_shown_by_name_or_number() {
            assert_eq!(user_name(0), "root");
            assert_eq!(user_label(0), "root (uid 0)");
            // An id nobody has is shown as a number.
            assert_eq!(user_label(3_999_999_999), "uid 3999999999");
            assert_eq!(group_label(3_999_999_999), "gid 3999999999");
        }
    }
}

#[cfg(not(unix))]
mod identity {
    pub fn print() -> bool {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "?".into());
        let domain = std::env::var("USERDOMAIN").unwrap_or_default();
        if domain.is_empty() {
            println!("  account:  {user}");
        } else {
            println!("  account:  {domain}\\{user}");
        }
        false
    }

    pub fn umask() -> Option<u32> {
        None
    }

    pub fn user_name(uid: u32) -> String {
        uid.to_string()
    }

    pub fn group_name(gid: u32) -> String {
        gid.to_string()
    }

    /// The account, for the advice (Windows has no process group to show).
    pub fn current() -> (String, String) {
        (
            std::env::var("USERNAME").unwrap_or_else(|_| "<account>".into()),
            String::new(),
        )
    }
}

#[cfg(unix)]
mod folder_details {
    use std::{os::unix::fs::MetadataExt, path::Path};

    use super::identity::{group_label, group_name, user_label};

    pub fn print(storage: &Path) {
        let Ok(metadata) = std::fs::metadata(storage) else {
            return;
        };
        let mode = metadata.mode() & 0o7777;
        println!(
            "  owner:    {}, group {}",
            user_label(metadata.uid()),
            group_label(metadata.gid())
        );
        let mut notes = Vec::new();
        if mode & 0o2000 != 0 {
            notes.push(format!(
                "setgid: new items get the group {}",
                group_name(metadata.gid())
            ));
        }
        if mode & 0o1000 != 0 {
            notes.push("sticky: only owners can rename or delete items".to_owned());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join("; "))
        };
        println!("  mode:     {mode:04o}{notes}");
        match has_default_acl(storage) {
            Some(true) => println!("  ACL:      a default ACL is set (getfacl shows it)"),
            Some(false) => println!("  ACL:      no default ACL"),
            None => {}
        }
    }

    /// Whether the folder has a default ACL (Linux; `None` elsewhere or if
    /// the filesystem has no ACLs).
    pub fn has_default_acl(path: &Path) -> Option<bool> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            use rustix::io::Errno;
            let mut buf = [0u8; 512];
            match rustix::fs::getxattr(path, "system.posix_acl_default", &mut buf[..]) {
                Ok(len) => Some(len > 0),
                Err(Errno::RANGE) => Some(true),
                Err(Errno::NODATA) => Some(false),
                Err(_) => None,
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = path;
            None
        }
    }
}

#[cfg(not(unix))]
mod folder_details {
    use std::path::Path;

    pub fn print(storage: &Path) {
        if let Ok(metadata) = std::fs::metadata(storage)
            && metadata.permissions().readonly()
        {
            println!("  note:     the folder has the read-only attribute");
        }
        println!("  ACL:      see `icacls {}`", storage.display());
    }

    pub fn has_default_acl(_path: &Path) -> Option<bool> {
        None
    }
}
