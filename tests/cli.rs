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

#[tokio::test]
async fn import_v3_config_carries_the_settings_over() {
    let app = TestApp::new().with_admin().await;
    let v3 = app.root().join("v3");
    std::fs::create_dir_all(v3.join("config")).unwrap();
    let local_php = v3.join("config/local.php");
    std::fs::write(
        &local_php,
        "<?php\ndeclare(strict_types=1);\n\
         $STORAGE_ROOT = dirname(__DIR__) . '/storage';\n\
         $DOWNLOAD_RATE_LIMIT_MB = 10;\n\
         $READ_ONLY = true;\n\
         $DELETE_ENABLED = false;\n\
         $FILE_OWNER = 'www-data';\n\
         $ROOT = getenv('X');\n",
    )
    .unwrap();
    let file = local_php.to_str().unwrap();
    let settings = || async { app.get("/api/v1/admin/settings").await.json() };

    let dry_run = nanocloud(
        &app.data_dir(),
        &["import-v3-config", "--dry-run", file],
        None,
    );
    assert!(dry_run.status.success(), "{dry_run:?}");
    let report = stdout(&dry_run);
    assert!(
        report.contains("line 3: $STORAGE_ROOT = dirname(__DIR__) . '/storage';"),
        "{report}"
    );
    assert!(report.contains("! not understood"), "{report}");
    assert!(report.contains("Dry run: nothing was changed."), "{report}");
    assert_eq!(settings().await["readOnly"], false);

    let output = nanocloud(&app.data_dir(), &["import-v3-config", file], None);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).contains("Restart NanoCloud"));

    // The runtime settings apply at once.
    let settings = settings().await;
    assert_eq!(settings["readOnly"], true);
    assert_eq!(settings["downloadRateLimitPerDownload"], 10 * 1024 * 1024);
    assert_eq!(settings["defaultUserPermissions"]["delete"], false);
    assert_eq!(settings["publicPermissions"]["delete"], false);

    // The storage folder after a restart.
    let app = app.restart();
    assert_eq!(app.state.config.storage_dir, v3.join("storage"));
    assert!(v3.join("storage").is_dir());
}

#[test]
fn import_v3_config_needs_an_existing_installation() {
    let dir = tempfile::tempdir().unwrap();
    let local_php = dir.path().join("local.php");
    std::fs::write(&local_php, "<?php $READ_ONLY = true;").unwrap();
    let output = nanocloud(
        &dir.path().join("data"),
        &["import-v3-config", local_php.to_str().unwrap()],
        None,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no database found"));
    assert!(!dir.path().join("data").exists(), "nothing was created");
}
