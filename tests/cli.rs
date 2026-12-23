//! The host-side account commands, run as a real process against a live
//! instance (the server keeps its database open, as in production).

mod common;

use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

use axum::http::StatusCode;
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
async fn reset_password_while_running_revokes_sessions() {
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
async fn reset_password_generates_one_by_default() {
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
async fn admin_create_completes_setup() {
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
async fn setup_token_can_be_reissued() {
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

/// `nanocloud health`, as Docker's HEALTHCHECK runs it: against a real
/// `serve` process, finding the port in config.toml like the server does.
#[test]
fn health_reports_whether_the_server_answers() {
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

    let mut server = Command::new(env!("CARGO_BIN_EXE_nanocloud"))
        .arg("--data")
        .arg(data.path())
        .arg("serve")
        .env_remove("NANOCLOUD_DATA")
        .env_remove("NANOCLOUD_BIND")
        .env_remove("NANOCLOUD_PORT")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the server");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let healthy = loop {
        let output = nanocloud(data.path(), &["health", "--timeout", "1"], None);
        if output.status.success() {
            break Some(output);
        }
        if std::time::Instant::now() > deadline {
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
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
fn doctor_reports_items_nanocloud_cannot_change() {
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
async fn commands_find_the_installation_without_data() {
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
fn a_broken_installation_record_is_reported() {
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
async fn backup_while_running_writes_a_zip() {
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
