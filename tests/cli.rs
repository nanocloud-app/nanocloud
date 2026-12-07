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
