//! The host-side account commands, run as a real process against a live
//! instance (the server keeps its database open, as in production).

mod common;

use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use common::{ADMIN_NAME, ADMIN_PASSWORD, TestApp};

fn nanocloud(data_dir: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nanocloud"))
        .arg("--data")
        .arg(data_dir)
        .args(args)
        .env_remove("NANOCLOUD_DATA")
        .env_remove("NANOCLOUD_PORT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the nanocloud binary");
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test]
async fn cli_reset_password_ends_sessions_of_a_running_server() {
    let app = TestApp::new().with_admin().await;
    assert_eq!(app.get("/api/v1/me").await.status, StatusCode::OK);

    let output = nanocloud(
        &app.data_dir(),
        &["admin", "reset-password", "--password-stdin"],
        Some("brand-new-password\n"),
    );
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).contains("1 active session(s) were logged out"));

    assert_eq!(app.get("/api/v1/me").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login(ADMIN_NAME, ADMIN_PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.login(ADMIN_NAME, "brand-new-password").await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn cli_reset_password_generates_a_password() {
    let app = TestApp::new().with_admin().await;
    let output = nanocloud(
        &app.data_dir(),
        &["admin", "reset-password", "--user", ADMIN_NAME],
        None,
    );
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    let password = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("New password: "))
        .expect("the generated password is printed");
    assert_eq!(app.login(ADMIN_NAME, password).await.status, StatusCode::OK);

    let unknown = nanocloud(
        &app.data_dir(),
        &["admin", "reset-password", "--user", "ghost"],
        None,
    );
    assert!(!unknown.status.success());
}

#[tokio::test]
async fn cli_admin_create_completes_setup() {
    let app = TestApp::new();
    let token = app.setup_token.clone().unwrap();

    let output = nanocloud(
        &app.data_dir(),
        &["admin", "create", "--user", "root2", "--password-stdin"],
        Some("root2-password\n"),
    );
    assert!(output.status.success(), "{output:?}");

    // The running server notices: no more setup, and the token is dead.
    assert_eq!(app.get("/").await.header("location"), Some("login"));
    let setup = app
        .post_json(
            "/api/v1/setup",
            serde_json::json!({ "token": token, "username": "late", "password": "late-password" }),
        )
        .await;
    assert_eq!(setup.status, StatusCode::CONFLICT);
    assert_eq!(
        app.login("root2", "root2-password").await.status,
        StatusCode::OK
    );

    let list = nanocloud(&app.data_dir(), &["user", "list"], None);
    assert!(stdout(&list).contains("root2"), "{list:?}");

    let token = nanocloud(&app.data_dir(), &["admin", "setup-token"], None);
    assert!(
        !token.status.success(),
        "no setup token once an admin exists"
    );
}

#[tokio::test]
async fn cli_can_reissue_the_setup_token() {
    let app = TestApp::new();
    let old = app.setup_token.clone().unwrap();
    let output = nanocloud(&app.data_dir(), &["admin", "setup-token"], None);
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    let new = text
        .split("token=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a setup link is printed")
        .to_owned();
    assert_ne!(new, old);

    let attempt = |token: String| {
        app.post_json(
            "/api/v1/setup",
            serde_json::json!({ "token": token, "username": "boss", "password": "long-enough" }),
        )
    };
    assert_eq!(attempt(old).await.status, StatusCode::FORBIDDEN);
    assert_eq!(attempt(new).await.status, StatusCode::CREATED);
}

/// A port that was free a moment ago (the listener is closed again).
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// `nanocloud health`, as a Docker health check runs it: against a real
/// `serve` process, finding the port in config.toml like the server does.
/// Starts `nanocloud serve` on `data_dir`, whose config.toml chooses the
/// address.
fn start_server(data_dir: &Path) -> std::process::Child {
    start_server_logging(data_dir, Stdio::null())
}

/// [`start_server`], with the server's log written to `log`.
fn start_server_logging(data_dir: &Path, log: Stdio) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_nanocloud"))
        .arg("--data")
        .arg(data_dir)
        .arg("serve")
        .env_remove("NANOCLOUD_DATA")
        .env_remove("NANOCLOUD_BIND")
        .env_remove("NANOCLOUD_PORT")
        .stdout(log)
        .stderr(Stdio::null())
        .spawn()
        .expect("start the server")
}

/// The first successful `nanocloud health`, or `None` after 30 seconds.
fn wait_until_healthy(data_dir: &Path) -> Option<Output> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let output = nanocloud(data_dir, &["health", "--timeout", "1"], None);
        if output.status.success() {
            return Some(output);
        }
        if std::time::Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A data directory whose server listens on a free local port.
fn listening_on_a_free_port() -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join("config.toml"),
        format!("bind = \"127.0.0.1\"\nport = {}\n", free_port()),
    )
    .unwrap();
    data
}

#[test]
fn cli_health_reports_whether_the_server_is_up() {
    let data = tempfile::tempdir().unwrap();
    let port = free_port();
    std::fs::write(
        data.path().join("config.toml"),
        format!("bind = \"127.0.0.1\"\nport = {port}\n"),
    )
    .unwrap();

    // Nothing listens yet.
    let output = nanocloud(data.path(), &["health", "--timeout", "1"], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("is not healthy"));

    let mut server = start_server(data.path());
    let healthy = wait_until_healthy(data.path());
    server.kill().unwrap();
    server.wait().unwrap();

    let output = healthy.expect("the server became healthy");
    assert_eq!(
        stdout(&output).trim(),
        format!("ok (http://127.0.0.1:{port})")
    );
}

/// `nanocloud doctor` lists what NanoCloud cannot change, exits with 3
/// while there is something, and with 0 once it is fixed. It changes
/// nothing itself.
#[cfg(unix)]
#[test]
fn cli_doctor_reports_items_it_cannot_change() {
    use std::os::unix::fs::PermissionsExt;

    if rustix_is_root() {
        return; // root passes every check
    }
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("config.toml"), "new_dir_mode = \"0775\"\n").unwrap();
    let locked = data.path().join("storage/Music/Locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("song.mp3"), "la").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();

    let output = nanocloud(data.path(), &["doctor"], None);
    let text = stdout(&output);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(3), "{text}");
    assert!(text.contains("Music/Locked/"), "{text}");
    assert!(text.contains("read-only for NanoCloud"), "{text}");
    assert!(text.contains("0775 (new_dir_mode)"), "{text}");

    let output = nanocloud(data.path(), &["doctor"], None);
    assert!(output.status.success(), "{}", stdout(&output));
    assert!(stdout(&output).contains("Result: no problem found."));
}

/// Runs `nanocloud` without `--data`, as an installed one is: the data
/// directory comes from the user installation record in `config_home`.
#[cfg(unix)]
fn nanocloud_installed(config_home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nanocloud"))
        .args(args)
        .current_dir(config_home)
        .env("XDG_CONFIG_HOME", config_home)
        .env_remove("NANOCLOUD_DATA")
        .env_remove("NANOCLOUD_PORT")
        .output()
        .expect("run the nanocloud binary")
}

/// After an installation, every command finds the data directory through
/// the installation record, from any directory; `--data` still wins.
#[cfg(unix)]
#[tokio::test]
async fn cli_finds_the_installation_without_a_data_flag() {
    let app = TestApp::new().with_admin().await;
    let config_home = tempfile::tempdir().unwrap();
    let record_dir = config_home.path().join("nanocloud");
    std::fs::create_dir_all(&record_dir).unwrap();
    std::fs::write(
        record_dir.join("install.env"),
        format!(
            "# Written by install.sh; read by the uninstaller and by nanocloud.\n\
             MODE='user'\nDATA_DIR='{}'\nSERVICE_KIND='none'\n",
            app.data_dir().display()
        ),
    )
    .unwrap();

    let output = nanocloud_installed(config_home.path(), &["user", "list"]);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).contains(ADMIN_NAME), "{output:?}");

    let output = nanocloud_installed(config_home.path(), &["migrate", "--status"]);
    assert!(output.status.success(), "{output:?}");

    // An explicit --data is used as given.
    let other = tempfile::tempdir().unwrap();
    let output = nanocloud_installed(
        config_home.path(),
        &[
            "--data",
            &other.path().display().to_string(),
            "user",
            "list",
        ],
    );
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("given with --data"), "{text}");
    // Nothing was created in the working directory.
    assert!(!config_home.path().join("data").exists());
}

/// A record that cannot be used is reported, not quietly replaced by
/// `./data`.
#[cfg(unix)]
#[test]
fn cli_reports_a_broken_installation_record() {
    let config_home = tempfile::tempdir().unwrap();
    let record_dir = config_home.path().join("nanocloud");
    std::fs::create_dir_all(&record_dir).unwrap();
    std::fs::write(record_dir.join("install.env"), "MODE='user'\n").unwrap();

    let output = nanocloud_installed(config_home.path(), &["user", "list"]);
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("has no DATA_DIR"), "{text}");
    assert!(!config_home.path().join("data").exists());
}

#[cfg(unix)]
fn rustix_is_root() -> bool {
    // The test crate does not depend on rustix: ask `id`.
    Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "0")
}

/// The entry names of a zip file, sorted.
fn zip_entries(path: &Path) -> Vec<String> {
    let zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    names
}

#[tokio::test]
async fn cli_backup_works_while_the_server_runs() {
    let app = TestApp::new().with_admin().await;
    let data = app.data_dir();

    // By default into backups/, named by the time.
    let output = nanocloud(&data, &["backup"], None);
    assert!(output.status.success(), "{output:?}");
    assert!(
        stdout(&output).contains("nanocloud.db and config.toml"),
        "{output:?}"
    );
    let made: Vec<_> = std::fs::read_dir(data.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(made.len(), 1, "{made:?}");
    let name = made[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with("nanocloud-backup-") && name.ends_with(".zip"),
        "{name}"
    );
    assert_eq!(
        zip_entries(&made[0]),
        ["config.toml", "manifest.json", "nanocloud.db"]
    );

    // The manifest says what the backup is.
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&made[0]).unwrap()).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_reader(zip.by_name("manifest.json").unwrap()).unwrap();
    assert_eq!(manifest["format"], 1);
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(manifest["origin"]["via"], "cli");
    assert_eq!(
        manifest["dataDir"],
        std::path::absolute(&data)
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );

    // The database in it has the admin account.
    let copy = app.root().join("copy.db");
    std::io::copy(
        &mut zip.by_name("nanocloud.db").unwrap(),
        &mut std::fs::File::create(&copy).unwrap(),
    )
    .unwrap();
    let users: i64 = rusqlite::Connection::open(&copy)
        .unwrap()
        .query_row("SELECT count(*) FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(users, 1);

    // A file of one's own choice, but never over an existing one.
    let target = app.root().join("mine.zip");
    let output = nanocloud(&data, &["backup", target.to_str().unwrap()], None);
    assert!(output.status.success(), "{output:?}");
    let output = nanocloud(&data, &["backup", target.to_str().unwrap()], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("already exists"));
}

fn count(db: &Path, sql: &str) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

/// A restore refuses to run next to a server, but a check does not.
#[test]
fn cli_restore_is_refused_until_the_server_stops() {
    let data = listening_on_a_free_port();
    let mut server = start_server(data.path());
    let healthy = wait_until_healthy(data.path());
    let backup = data.path().join("backup.zip");
    let file = backup.to_str().unwrap();
    let made = nanocloud(data.path(), &["backup", file], None);
    let check = nanocloud(data.path(), &["restore", "--check", file], None);
    let restore = nanocloud(data.path(), &["restore", "--yes", file], None);
    server.kill().unwrap();
    server.wait().unwrap();

    healthy.expect("the server became healthy");
    assert!(made.status.success(), "{made:?}");
    assert!(check.status.success(), "{check:?}");
    assert!(
        stdout(&check).contains("The backup can be restored. Nothing was changed."),
        "{check:?}"
    );
    assert_eq!(restore.status.code(), Some(1), "{restore:?}");
    let error = String::from_utf8_lossy(&restore.stderr);
    assert!(
        error.contains("NanoCloud is running on the data directory")
            && error.contains("Stop it first, then run the restore again."),
        "{error}"
    );

    // Stopped, it goes ahead.
    let restore = nanocloud(data.path(), &["restore", "--yes", file], None);
    assert!(restore.status.success(), "{restore:?}");
}

/// A backup restores into a new data directory, asking first; a second
/// restore backs up what it replaces.
#[tokio::test]
async fn cli_restore_into_a_new_data_directory() {
    let app = TestApp::new().with_admin().await;
    app.login(ADMIN_NAME, ADMIN_PASSWORD).await;
    let backup = app.root().join("backup.zip");
    let output = nanocloud(&app.data_dir(), &["backup", backup.to_str().unwrap()], None);
    assert!(output.status.success(), "{output:?}");
    let file = backup.to_str().unwrap();

    let data = app.root().join("new");
    let db = data.join("nanocloud.db");
    let output = nanocloud(&data, &["restore", "--check", file], None);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).contains("config.toml     : replaced by the backup's"));
    assert!(!db.exists());

    // No terminal to ask on, and no --yes.
    let output = nanocloud(&data, &["restore", file], None);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert!(stdout(&output).contains("Cancelled. Nothing was changed."));
    assert!(!db.exists());

    let output = nanocloud(&data, &["restore", "--yes", file], None);
    assert!(output.status.success(), "{output:?}");
    let text = stdout(&output);
    assert!(
        text.contains("Restored the database and config.toml."),
        "{text}"
    );
    assert!(text.contains("Everyone has to log in again."), "{text}");
    assert!(data.join("config.toml").is_file());
    assert_eq!(count(&db, "SELECT count(*) FROM sessions"), 0);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM audit_log WHERE action = 'backup.restore'"
        ),
        1
    );
    let output = nanocloud(&data, &["user", "list"], None);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).contains(ADMIN_NAME), "{output:?}");
    assert_eq!(
        std::fs::read_dir(&data).unwrap().count(),
        3,
        "only the database, config.toml and the lock"
    );

    let output = nanocloud(&data, &["restore", "--yes", "--keep-config", file], None);
    assert!(output.status.success(), "{output:?}");
    assert!(
        stdout(&output).contains("What it replaced is backed up in"),
        "{output:?}"
    );
    let safety: Vec<String> = std::fs::read_dir(data.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        safety.len() == 1 && safety[0].starts_with("pre-restore-"),
        "{safety:?}"
    );
}

#[test]
fn cli_restore_refuses_a_file_that_is_not_a_backup() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("notes.txt");
    std::fs::write(&file, "not a backup").unwrap();
    let output = nanocloud(
        data.path(),
        &["restore", "--yes", file.to_str().unwrap()],
        None,
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("is not a NanoCloud backup"), "{error}");
    assert!(!data.path().join("nanocloud.db").exists());
    assert!(!data.path().join("restore").exists());
}

/// An admin restores a backup over the API: the running `serve` stops,
/// restores it and starts again on the backup's data, in the same process.
#[test]
fn a_restore_over_the_api_restarts_the_server() {
    let data = listening_on_a_free_port();
    let create = |user: &str| {
        let output = nanocloud(
            data.path(),
            &["admin", "create", "--user", user, "--password-stdin"],
            Some(&format!("{ADMIN_PASSWORD}\n")),
        );
        assert!(output.status.success(), "{output:?}");
    };
    let log = data.path().join("server.log");
    let mut server = start_server_logging(data.path(), std::fs::File::create(&log).unwrap().into());
    let healthy = wait_until_healthy(data.path()).expect("the server became healthy");
    create(ADMIN_NAME);
    let backup = data.path().join("before.zip");
    let output = nanocloud(data.path(), &["backup", backup.to_str().unwrap()], None);
    assert!(output.status.success(), "{output:?}");
    create("later");

    let base = stdout(&healthy)
        .trim()
        .strip_prefix("ok (")
        .and_then(|rest| rest.strip_suffix(')'))
        .expect("health prints the address")
        .to_owned();

    let login = ureq::post(format!("{base}/api/v1/auth/login"))
        .header("content-type", "application/json")
        .send(format!(
            r#"{{"username":"{ADMIN_NAME}","password":"{ADMIN_PASSWORD}"}}"#
        ))
        .expect("the admin logs in");
    let cookie = login
        .headers()
        .get("set-cookie")
        .and_then(|value| value.to_str().ok()?.split(';').next())
        .expect("a session cookie")
        .to_owned();
    let response = ureq::post(format!("{base}/api/v1/admin/restore"))
        .header("cookie", &cookie)
        .header("x-current-password", BASE64.encode(ADMIN_PASSWORD))
        .send(std::fs::read(&backup).unwrap())
        .expect("the restore is accepted");
    assert_eq!(response.status(), 202);

    // Back on the backup's data, in the same process.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let restored = loop {
        // It fails while the database is being swapped: only a list counts.
        let list = nanocloud(data.path(), &["user", "list"], None);
        let done = list.status.success() && !stdout(&list).contains("later");
        if done || std::time::Instant::now() > deadline {
            break done;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let healthy = wait_until_healthy(data.path());
    let running = server.try_wait().unwrap().is_none();
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(
        restored,
        "the account made after the backup is gone; server log:\n{}",
        std::fs::read_to_string(&log).unwrap()
    );
    assert!(healthy.is_some(), "the server answers after the restore");
    assert!(running, "the server restarted in the same process");
}
