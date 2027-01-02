//! A request is authorized when its headers arrive, and its body may follow
//! much later. Rights taken away in between must count: every change is made
//! with the rights of the moment it is made.
//!
//! Each test holds a request's body back, takes the rights away, and only
//! then lets the body through. Nothing here depends on timing, except where
//! a test says so.

mod common;

use std::{io, path::PathBuf, time::Duration};

use axum::{
    body::{Body, Bytes},
    http::{Request, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use common::{TestApp, TestResponse};
use nanocloud::{db::users::Role, perms::Permissions};
use serde_json::{Value, json};
use tokio::sync::oneshot;

// -------------------------------------------------------------- helpers ---

/// A request whose body waits: the server has read the headers, and so
/// authorized the request, and is waiting for the body.
struct Held<'a> {
    app: &'a TestApp,
    request: axum::http::request::Builder,
    body: Vec<u8>,
}

impl<'a> Held<'a> {
    fn new(app: &'a TestApp, method: &str, uri: &str, cookie: &str, body: Vec<u8>) -> Self {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, body.len());
        Self { app, request, body }
    }

    fn json(app: &'a TestApp, method: &str, uri: &str, cookie: &str, body: &Value) -> Self {
        Self::new(app, method, uri, cookie, body.to_string().into_bytes())
    }

    fn header(mut self, name: &str, value: &str) -> Self {
        self.request = self.request.header(name, value);
        self
    }

    /// Sends the headers, runs `meanwhile` once the server waits for the
    /// body, then sends the body.
    async fn finish_after(self, meanwhile: impl Future<Output = ()>) -> TestResponse {
        let (waiting_tx, waiting_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let body = Bytes::from(self.body);
        let stream = futures_util::stream::once(async move {
            let _ = waiting_tx.send(());
            let _ = release_rx.await;
            Ok::<_, io::Error>(body)
        });
        let request = self.request.body(Body::from_stream(stream)).unwrap();
        let (response, ()) = tokio::join!(self.app.send(request), async {
            waiting_rx.await.expect("the server waits for the body");
            meanwhile.await;
            release_tx.send(()).unwrap();
        });
        response
    }
}

/// A request by the setup admin (the stored session), which must succeed.
async fn by_admin(app: &TestApp, method: &str, uri: &str, body: Option<Value>) -> TestResponse {
    let response = app.call(method, uri, body, None).await;
    assert!(
        response.status.is_success(),
        "{method} {uri}: {} {}",
        response.status,
        response.text()
    );
    response
}

async fn user_id(app: &TestApp, name: &str) -> i64 {
    let users = by_admin(app, "GET", "/api/v1/admin/users", None).await;
    users
        .json()
        .as_array()
        .unwrap()
        .iter()
        .find(|user| user["username"] == name)
        .and_then(|user| user["id"].as_i64())
        .unwrap_or_else(|| panic!("no user {name}"))
}

async fn user_exists(app: &TestApp, name: &str) -> bool {
    let users = by_admin(app, "GET", "/api/v1/admin/users", None).await;
    let users = users.json();
    users
        .as_array()
        .unwrap()
        .iter()
        .any(|user| user["username"] == name)
}

#[derive(Debug, Clone, Copy)]
enum Revoke {
    Demote,
    Disable,
    SignOut,
    NewPassword,
    Delete,
    NoPermissions,
}

impl Revoke {
    /// The setup admin takes rights away from account `name`.
    async fn apply(self, app: &TestApp, name: &str) {
        let uri = format!("/api/v1/admin/users/{}", user_id(app, name).await);
        let (method, uri, body) = match self {
            Self::Demote => ("PATCH", uri, Some(json!({ "role": "user" }))),
            Self::Disable => ("PATCH", uri, Some(json!({ "disabled": true }))),
            Self::SignOut => ("DELETE", format!("{uri}/sessions"), None),
            Self::NewPassword => (
                "POST",
                format!("{uri}/password"),
                Some(json!({ "password": "a-brand-new-password" })),
            ),
            Self::Delete => ("DELETE", uri, None),
            Self::NoPermissions => (
                "PATCH",
                uri,
                Some(json!({ "permissions": Permissions::NONE })),
            ),
        };
        by_admin(app, method, &uri, body).await;
    }

    /// What a request held across it must be answered.
    fn refusal(self) -> StatusCode {
        match self {
            // Still signed in, with fewer rights.
            Self::Demote | Self::NoPermissions => StatusCode::FORBIDDEN,
            // The session is gone.
            Self::Disable | Self::SignOut | Self::NewPassword | Self::Delete => {
                StatusCode::UNAUTHORIZED
            }
        }
    }
}

fn storage(app: &TestApp, path: &str) -> PathBuf {
    app.data_dir().join("storage").join(path)
}

/// How many temporary upload files there are.
fn temp_uploads(app: &TestApp) -> usize {
    std::fs::read_dir(storage(app, ".nanocloud/uploads"))
        .map(|dir| dir.count())
        .unwrap_or(0)
}

// ---------------------------------------------------------------- admin ---

#[tokio::test]
async fn an_admin_who_lost_their_rights_cannot_finish_creating_an_account() {
    let app = TestApp::new().with_admin().await;
    let revocations = [
        Revoke::Demote,
        Revoke::Disable,
        Revoke::SignOut,
        Revoke::NewPassword,
        Revoke::Delete,
    ];
    for (number, revoke) in revocations.into_iter().enumerate() {
        let name = format!("mallory{number}");
        let cookie = app.user_session(&name, Role::Admin, Permissions::ALL).await;
        let backdoor = format!("backdoor{number}");
        let body =
            json!({ "username": backdoor, "password": "backdoor-password", "role": "admin" });
        let response = Held::json(&app, "POST", "/api/v1/admin/users", &cookie, &body)
            .finish_after(revoke.apply(&app, &name))
            .await;
        assert_eq!(response.status, revoke.refusal(), "{revoke:?}");
        assert!(!user_exists(&app, &backdoor).await, "{revoke:?}");
    }
}

#[tokio::test]
async fn an_admin_who_lost_their_rights_cannot_finish_other_changes() {
    let app = TestApp::new().with_admin().await;
    let mallory = app
        .user_session("mallory", Role::Admin, Permissions::ALL)
        .await;
    let mallory_uri = format!("/api/v1/admin/users/{}", user_id(&app, "mallory").await);
    let owner = user_id(&app, common::ADMIN_NAME).await;

    // Promote themselves back.
    let response = Held::json(
        &app,
        "PATCH",
        &mallory_uri,
        &mallory,
        &json!({ "role": "admin" }),
    )
    .finish_after(Revoke::Demote.apply(&app, "mallory"))
    .await;
    assert_eq!(response.status, StatusCode::FORBIDDEN);
    by_admin(
        &app,
        "PATCH",
        &mallory_uri,
        Some(json!({ "role": "admin" })),
    )
    .await;

    // Turn public access on.
    let response = Held::json(
        &app,
        "PATCH",
        "/api/v1/admin/settings",
        &mallory,
        &json!({ "publicEnabled": true }),
    )
    .finish_after(Revoke::Demote.apply(&app, "mallory"))
    .await;
    assert_eq!(response.status, StatusCode::FORBIDDEN);
    let settings = by_admin(&app, "GET", "/api/v1/admin/settings", None).await;
    assert_eq!(settings.json()["publicEnabled"], false);
    by_admin(
        &app,
        "PATCH",
        &mallory_uri,
        Some(json!({ "role": "admin" })),
    )
    .await;

    // Set the owner's password.
    let response = Held::json(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{owner}/password"),
        &mallory,
        &json!({ "password": "mallory-was-here" }),
    )
    .finish_after(Revoke::Disable.apply(&app, "mallory"))
    .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    let login = app.login(common::ADMIN_NAME, common::ADMIN_PASSWORD).await;
    assert_eq!(login.status, StatusCode::OK, "the owner's password changed");
}

#[tokio::test]
async fn an_admin_who_lost_their_rights_cannot_finish_a_restore() {
    let app = TestApp::new().with_admin().await;
    let backup = by_admin(&app, "GET", "/api/v1/admin/backup", None)
        .await
        .body
        .to_vec();
    let mallory = app
        .user_session("mallory", Role::Admin, Permissions::ALL)
        .await;

    let response = Held::new(&app, "POST", "/api/v1/admin/restore", &mallory, backup)
        .header("x-current-password", &BASE64.encode("mallory-password"))
        .finish_after(Revoke::Disable.apply(&app, "mallory"))
        .await;
    assert_eq!(
        response.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        response.text()
    );
    assert!(app.state.lifecycle.take_restore().is_none());
    assert!(
        !app.data_dir().join("restore").exists(),
        "upload left behind"
    );
}

// -------------------------------------------------------------- account ---

#[tokio::test]
async fn an_ended_session_cannot_finish_changing_the_account() {
    let app = TestApp::new().with_admin().await;
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;

    let response = Held::json(
        &app,
        "PUT",
        "/api/v1/me/preferences",
        &bob,
        &json!({ "theme": "dark" }),
    )
    .finish_after(Revoke::SignOut.apply(&app, "bob"))
    .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);

    let bob = app
        .login("bob", "bob-password")
        .await
        .session_cookie()
        .unwrap();
    let prefs = app
        .call("GET", "/api/v1/me/preferences", None, Some(&bob))
        .await;
    assert_ne!(prefs.json()["theme"], "dark");

    let change = json!({ "current": "bob-password", "new": "chosen-by-mallory" });
    let response = Held::json(&app, "POST", "/api/v1/me/password", &bob, &change)
        .finish_after(Revoke::SignOut.apply(&app, "bob"))
        .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login("bob", "bob-password").await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_deleted_users_request_cannot_change_the_account_that_got_their_id() {
    let app = TestApp::new().with_admin().await;
    let temp = app
        .user_session("temp", Role::User, Permissions::NONE)
        .await;
    let old_id = user_id(&app, "temp").await;

    let mut successor = String::new();
    let response = Held::json(
        &app,
        "PUT",
        "/api/v1/me/preferences",
        &temp,
        &json!({ "theme": "dark" }),
    )
    .finish_after(async {
        Revoke::Delete.apply(&app, "temp").await;
        successor = app
            .user_session("successor", Role::User, Permissions::NONE)
            .await;
        assert_eq!(user_id(&app, "successor").await, old_id, "the ID is reused");
    })
    .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    let prefs = app
        .call("GET", "/api/v1/me/preferences", None, Some(&successor))
        .await;
    assert_ne!(prefs.json()["theme"], "dark");
}

// ---------------------------------------------------------------- files ---

#[tokio::test]
async fn file_changes_need_the_permission_when_they_are_made() {
    let app = TestApp::new().with_admin().await;
    std::fs::create_dir(storage(&app, "Archive")).unwrap();
    std::fs::write(storage(&app, "keep.txt"), "important").unwrap();

    let requests = [
        ("mkdir", json!({ "name": "planted" })),
        (
            "rename",
            json!({ "path": "keep.txt", "newName": "gone.txt" }),
        ),
        ("move", json!({ "paths": ["keep.txt"], "to": "Archive" })),
        ("delete", json!({ "paths": ["keep.txt"] })),
    ];
    for (number, (operation, body)) in requests.iter().enumerate() {
        for (suffix, revoke) in [("a", Revoke::NoPermissions), ("b", Revoke::Disable)] {
            let name = format!("eve{number}{suffix}");
            let eve = app.user_session(&name, Role::User, Permissions::ALL).await;
            let uri = format!("/api/v1/fs/{operation}");
            let response = Held::json(&app, "POST", &uri, &eve, body)
                .finish_after(revoke.apply(&app, &name))
                .await;
            assert_eq!(response.status, revoke.refusal(), "{operation} {revoke:?}");
            assert!(
                storage(&app, "keep.txt").is_file(),
                "{operation} {revoke:?}"
            );
            assert!(!storage(&app, "planted").exists(), "{operation} {revoke:?}");
        }
    }
}

#[tokio::test]
async fn a_public_visitors_request_needs_public_access_when_it_is_carried_out() {
    let app = TestApp::new().with_admin().await;
    std::fs::write(storage(&app, "keep.txt"), "important").unwrap();
    by_admin(
        &app,
        "PATCH",
        "/api/v1/admin/settings",
        Some(json!({ "publicEnabled": true, "publicPermissions": Permissions::ALL })),
    )
    .await;

    let body = json!({ "paths": ["keep.txt"] });
    let response = Held::json(&app, "POST", "/api/v1/fs/delete", "", &body)
        .finish_after(async {
            let off = json!({ "publicEnabled": false });
            by_admin(&app, "PATCH", "/api/v1/admin/settings", Some(off)).await;
        })
        .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert!(storage(&app, "keep.txt").is_file());
}

// -------------------------------------------------------------- uploads ---

/// Opens an upload of `name` (3 bytes, one chunk) and returns its ID.
async fn open_upload(app: &TestApp, cookie: &str, name: &str) -> String {
    let body = json!({ "name": name, "size": 3, "fingerprint": name });
    let response = app
        .call("POST", "/api/v1/uploads", Some(body), Some(cookie))
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    response.json()["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_upload_needs_the_permission_when_its_data_has_arrived() {
    let app = TestApp::new().with_admin().await;

    // Opening a session.
    let eve = app.user_session("eve1", Role::User, Permissions::ALL).await;
    let body = json!({ "name": "a.txt", "size": 3, "fingerprint": "a" });
    let response = Held::json(&app, "POST", "/api/v1/uploads", &eve, &body)
        .finish_after(Revoke::NoPermissions.apply(&app, "eve1"))
        .await;
    assert_eq!(response.status, StatusCode::FORBIDDEN);
    assert_eq!(temp_uploads(&app), 0);

    // A whole file in one request.
    let eve = app.user_session("eve2", Role::User, Permissions::ALL).await;
    let uri = "/api/v1/uploads/file?name=planted.txt";
    let response = Held::new(&app, "POST", uri, &eve, b"planted".to_vec())
        .finish_after(Revoke::Disable.apply(&app, "eve2"))
        .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert!(!storage(&app, "planted.txt").exists());
    assert_eq!(temp_uploads(&app), 0);

    // A chunk: it is not counted as received.
    let eve = app.user_session("eve3", Role::User, Permissions::ALL).await;
    let id = open_upload(&app, &eve, "b.txt").await;
    let uri = format!("/api/v1/uploads/{id}/chunks/0");
    let response = Held::new(&app, "PUT", &uri, &eve, b"abc".to_vec())
        .finish_after(Revoke::NoPermissions.apply(&app, "eve3"))
        .await;
    assert_eq!(response.status, StatusCode::FORBIDDEN);
    let status = app
        .call("GET", &format!("/api/v1/uploads/{id}"), None, Some(&eve))
        .await;
    assert_eq!(status.json()["bytesReceived"], 0);
}

#[tokio::test]
async fn a_demoted_admin_cannot_finish_an_upload_into_a_hidden_folder() {
    let app = TestApp::new().with_admin().await;
    let mallory = app
        .user_session("mallory", Role::Admin, Permissions::ALL)
        .await;
    let uri = "/api/v1/uploads/file?path=.secret&name=a.txt&createFolders=1";
    let response = Held::new(&app, "POST", uri, &mallory, b"abc".to_vec())
        .finish_after(Revoke::Demote.apply(&app, "mallory"))
        .await;
    assert_eq!(
        response.status,
        StatusCode::NOT_FOUND,
        "{}",
        response.text()
    );
    assert!(!storage(&app, ".secret").exists());
}

/// Completing and cancelling wait for chunks still arriving, which can take
/// as long as their sender likes: the rights of the moment the wait ends
/// count.
#[tokio::test]
async fn completing_and_cancelling_check_again_after_waiting_for_chunks() {
    let app = TestApp::new().with_admin().await;
    for (number, (method, suffix)) in [("POST", "/complete"), ("DELETE", "")]
        .into_iter()
        .enumerate()
    {
        let name = format!("eve{number}");
        let eve = app.user_session(&name, Role::User, Permissions::ALL).await;
        let file = format!("{name}.txt");
        let id = open_upload(&app, &eve, &file).await;
        let chunk = format!("/api/v1/uploads/{id}/chunks/0");
        let target = format!("/api/v1/uploads/{id}{suffix}");

        let (start_tx, start_rx) = oneshot::channel::<()>();
        let (chunk_response, response) = tokio::join!(
            Held::new(&app, "PUT", &chunk, &eve, b"abc".to_vec()).finish_after(async {
                // A second copy of the chunk, so nothing is missing.
                let request = Request::put(&chunk)
                    .header(header::COOKIE, &eve)
                    .header(header::CONTENT_LENGTH, 3)
                    .body(Body::from("abc"))
                    .unwrap();
                assert_eq!(app.send(request).await.status, StatusCode::NO_CONTENT);
                start_tx.send(()).unwrap();
                // Time for the request below to start waiting. If it has not
                // by then, it is refused as a new request would be.
                tokio::time::sleep(Duration::from_millis(200)).await;
                Revoke::SignOut.apply(&app, &name).await;
            }),
            async {
                start_rx.await.unwrap();
                app.call(method, &target, None, Some(&eve)).await
            },
        );
        assert_eq!(chunk_response.status, StatusCode::UNAUTHORIZED);
        assert_eq!(response.status, StatusCode::UNAUTHORIZED, "{method}");
        assert!(!storage(&app, &file).exists());
        let part = storage(&app, &format!(".nanocloud/uploads/{id}.part"));
        assert!(part.is_file(), "{method}: the session was ended");
    }
}
