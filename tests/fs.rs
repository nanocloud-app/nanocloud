//! The filesystem API: listing, search, folder creation, rename, move and
//! delete, with permissions, hidden items and attempts to escape the
//! storage.

mod common;

use std::{fs, path::Path};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use common::{TestApp, TestResponse, json_request};
use nanocloud::{
    db::{settings, users::Role},
    perms::Permissions,
};
use serde_json::{Value, json};

/// An instance with an admin session and a few items in the storage:
///
/// ```text
/// Docs/            Docs/report.pdf   Docs/.secret
/// Music/           Music/song.mp3
/// .git/            notes.txt
/// ```
async fn app() -> TestApp {
    let app = TestApp::new().with_admin().await;
    let root = storage(&app);
    fs::create_dir_all(root.join("Docs")).unwrap();
    fs::create_dir_all(root.join("Music")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("Docs/report.pdf"), "pdf").unwrap();
    fs::write(root.join("Docs/.secret"), "s").unwrap();
    fs::write(root.join("Music/song.mp3"), "la la").unwrap();
    fs::write(root.join("notes.txt"), "hello").unwrap();
    app
}

fn storage(app: &TestApp) -> &Path {
    app.state.storage.root()
}

/// Creates a regular user and returns their session cookie.
async fn user(app: &TestApp, name: &str, perms: Permissions) -> String {
    app.create_user(name, "user-password", Role::User, perms)
        .await;
    let response = app.login(name, "user-password").await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.session_cookie().unwrap()
}

/// A GET with an explicit cookie (`""` for the public visitor).
async fn get_as(app: &TestApp, cookie: &str, uri: &str) -> TestResponse {
    let request = Request::get(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    app.send(request).await
}

/// A JSON POST with an explicit cookie.
async fn post_as(app: &TestApp, cookie: &str, uri: &str, body: Value) -> TestResponse {
    let request = json_request(uri)
        .header(header::COOKIE, cookie)
        .body(Body::from(body.to_string()))
        .unwrap();
    app.send(request).await
}

fn names(listing: &Value) -> Vec<&str> {
    listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

fn error_code(response: &TestResponse) -> String {
    response.json()["error"]["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn set_bool(app: &TestApp, setting: settings::Setting<bool>, value: bool) {
    app.state
        .db
        .write(move |tx| setting.set(tx, &value))
        .await
        .unwrap();
}

async fn enable_public(app: &TestApp, permissions: Permissions) {
    set_bool(app, settings::PUBLIC_ENABLED, true).await;
    app.state
        .db
        .write(move |tx| settings::PUBLIC_PERMISSIONS.set(tx, &permissions))
        .await
        .unwrap();
}

/// Parses an NDJSON body into its lines.
fn ndjson(response: &TestResponse) -> Vec<Value> {
    response
        .text()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

// -------------------------------------------------------------- listing ---

#[tokio::test]
async fn file_listing_shows_folders_first_and_no_hidden_items() {
    let app = app().await;
    let response = app.get("/api/v1/fs/list").await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    let listing = response.json();
    assert_eq!(listing["path"], "");
    // `.nanocloud` (the private folder) and `.git` are not listed.
    assert_eq!(names(&listing), ["Docs", "Music", "notes.txt"]);

    let docs = &listing["items"][0];
    assert_eq!(docs["type"], "dir");
    assert_eq!(docs["count"], 1, "the hidden .secret is not counted");
    assert!(docs.get("size").is_none());
    let notes = &listing["items"][2];
    assert_eq!(
        (notes["type"].as_str(), notes["size"].as_u64()),
        (Some("file"), Some(5))
    );
    assert!(notes["mtime"].as_i64().unwrap() > 0);

    let meter = &listing["storage"];
    assert!(meter["totalBytes"].as_u64().unwrap() > 0);
    assert!(meter["freeBytes"].as_u64().is_some());
    assert!(meter["usedBytes"].as_u64().is_some());
}

#[tokio::test]
async fn files_added_outside_nanocloud_show_up_immediately() {
    let app = app().await;
    fs::write(storage(&app).join("Music/copied-over-smb.flac"), "x").unwrap();
    let listing = app.get("/api/v1/fs/list?path=Music").await.json();
    assert_eq!(names(&listing), ["copied-over-smb.flac", "song.mp3"]);
}

#[tokio::test]
async fn hidden_files_are_listed_only_for_admins() {
    let app = app().await;
    let admin_view = app.get("/api/v1/fs/list?hidden=1").await.json();
    assert_eq!(names(&admin_view), [".git", "Docs", "Music", "notes.txt"]);
    let docs = app
        .get("/api/v1/fs/list?path=Docs&hidden=true")
        .await
        .json();
    assert_eq!(names(&docs), [".secret", "report.pdf"]);

    let cookie = user(&app, "bob", Permissions::ALL).await;
    let user_view = get_as(&app, &cookie, "/api/v1/fs/list?hidden=1")
        .await
        .json();
    assert_eq!(names(&user_view), ["Docs", "Music", "notes.txt"]);
    let into_hidden = get_as(&app, &cookie, "/api/v1/fs/list?path=.git").await;
    assert_eq!(into_hidden.status, StatusCode::NOT_FOUND);
    // Nor can a user create or rename to a hidden name.
    let dot = post_as(&app, &cookie, "/api/v1/fs/mkdir", json!({"name": ".x"})).await;
    assert_eq!(dot.status, StatusCode::BAD_REQUEST);
    let delete = post_as(
        &app,
        &cookie,
        "/api/v1/fs/delete",
        json!({"paths": ["Docs/.secret"]}),
    )
    .await;
    assert_eq!(delete.json()["failed"][0]["code"], "not_found");
    assert!(storage(&app).join("Docs/.secret").exists());
}

#[tokio::test]
async fn file_api_rejects_traversal_and_bad_paths() {
    let app = app().await;
    for (uri, status) in [
        ("/api/v1/fs/list?path=..", StatusCode::BAD_REQUEST),
        ("/api/v1/fs/list?path=Docs/../..", StatusCode::BAD_REQUEST),
        ("/api/v1/fs/list?path=%00", StatusCode::BAD_REQUEST),
        ("/api/v1/fs/list?path=nope", StatusCode::NOT_FOUND),
        ("/api/v1/fs/list?path=notes.txt", StatusCode::BAD_REQUEST),
        // The private folder does not exist as far as clients can tell,
        // even for admins.
        ("/api/v1/fs/list?path=.nanocloud", StatusCode::NOT_FOUND),
        (
            "/api/v1/fs/list?path=.NanoCloud&hidden=1",
            StatusCode::NOT_FOUND,
        ),
    ] {
        let response = app.get(uri).await;
        assert_eq!(response.status, status, "{uri}: {}", response.text());
        assert!(response.json()["error"]["message"].is_string());
    }
    let into_private = app
        .post_json(
            "/api/v1/fs/mkdir",
            json!({"path": ".nanocloud", "name": "x"}),
        )
        .await;
    assert_eq!(into_private.status, StatusCode::NOT_FOUND);
    let rename_private = app
        .post_json(
            "/api/v1/fs/rename",
            json!({"path": ".nanocloud", "newName": "x"}),
        )
        .await;
    assert_eq!(rename_private.status, StatusCode::NOT_FOUND);
    let root = app
        .post_json("/api/v1/fs/rename", json!({"path": "", "newName": "x"}))
        .await;
    assert_eq!(root.status, StatusCode::BAD_REQUEST);
    assert!(storage(&app).join(".nanocloud").is_dir());
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_cannot_escape_the_storage() {
    use std::os::unix::fs::symlink;
    let app = app().await;
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("passwd"), "root:x:0:0").unwrap();
    symlink(outside.path(), storage(&app).join("escape")).unwrap();
    symlink(
        storage(&app).join(".nanocloud"),
        storage(&app).join("private"),
    )
    .unwrap();
    symlink(storage(&app).join("Music"), storage(&app).join("Tunes")).unwrap();

    // Escaping links are not listed, and cannot be entered or written into.
    let listing = app.get("/api/v1/fs/list").await.json();
    assert_eq!(names(&listing), ["Docs", "Music", "Tunes", "notes.txt"]);
    for path in ["escape", "private"] {
        let response = app.get(&format!("/api/v1/fs/list?path={path}")).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
    }
    let mkdir = app
        .post_json("/api/v1/fs/mkdir", json!({"path": "escape", "name": "x"}))
        .await;
    assert_eq!(mkdir.status, StatusCode::NOT_FOUND);
    let moved = app
        .post_json(
            "/api/v1/fs/move",
            json!({"paths": ["notes.txt"], "to": "escape"}),
        )
        .await;
    assert_eq!(moved.status, StatusCode::NOT_FOUND);
    assert!(!outside.path().join("x").exists());
    assert!(storage(&app).join("notes.txt").exists());

    // Links inside the storage work; deleting one keeps its target.
    let tunes = app.get("/api/v1/fs/list?path=Tunes").await.json();
    assert_eq!(names(&tunes), ["song.mp3"]);
    let deleted = app
        .post_json("/api/v1/fs/delete", json!({"paths": ["Tunes", "escape"]}))
        .await
        .json();
    assert_eq!(deleted["done"], json!(["Tunes", "escape"]));
    assert!(storage(&app).join("Music/song.mp3").exists());
    assert!(outside.path().join("passwd").exists());
}

// ------------------------------------------------------------- changing ---

#[tokio::test]
async fn file_api_create_rename_move_and_delete() {
    let app = app().await;

    let created = app
        .post_json("/api/v1/fs/mkdir", json!({"path": "Docs", "name": "2024"}))
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    assert_eq!(created.json()["name"], "2024");
    assert_eq!(created.json()["type"], "dir");
    assert!(storage(&app).join("Docs/2024").is_dir());

    let again = app
        .post_json("/api/v1/fs/mkdir", json!({"path": "Docs", "name": "2024"}))
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    for bad in ["a/b", "..", "what?", "", " x", "CON"] {
        let response = app
            .post_json("/api/v1/fs/mkdir", json!({"name": bad}))
            .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{bad:?}");
    }

    let renamed = app
        .post_json(
            "/api/v1/fs/rename",
            json!({"path": "notes.txt", "newName": "Notes.md"}),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text());
    assert_eq!(renamed.json()["path"], "Notes.md");
    let taken = app
        .post_json(
            "/api/v1/fs/rename",
            json!({"path": "Notes.md", "newName": "Docs"}),
        )
        .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert!(
        storage(&app).join("Docs/report.pdf").exists(),
        "nothing was overwritten"
    );

    let moved = app
        .post_json(
            "/api/v1/fs/move",
            json!({"paths": ["Notes.md", "Music", "Music/song.mp3", "missing"], "to": "Docs/2024"}),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
    let moved = moved.json();
    // `Music/song.mp3` travels with `Music`.
    assert_eq!(moved["done"], json!(["Music", "Notes.md"]));
    assert_eq!(moved["failed"][0]["path"], "missing");
    assert_eq!(moved["failed"][0]["code"], "not_found");
    assert!(storage(&app).join("Docs/2024/Music/song.mp3").exists());

    let into_itself = app
        .post_json(
            "/api/v1/fs/move",
            json!({"paths": ["Docs"], "to": "Docs/2024/Music"}),
        )
        .await
        .json();
    assert_eq!(into_itself["done"], json!([]));
    assert_eq!(into_itself["failed"][0]["code"], "bad_request");
    let no_target = app
        .post_json(
            "/api/v1/fs/move",
            json!({"paths": ["Docs"], "to": "nowhere"}),
        )
        .await;
    assert_eq!(no_target.status, StatusCode::NOT_FOUND);

    let deleted = app
        .post_json(
            "/api/v1/fs/delete",
            json!({"paths": ["Docs", "Docs/report.pdf", "..", "gone"]}),
        )
        .await
        .json();
    assert_eq!(deleted["done"], json!(["Docs"]));
    let failed: Vec<&str> = deleted["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(failed, ["..", "gone"]);
    assert!(!storage(&app).join("Docs").exists());

    let empty = app
        .post_json("/api/v1/fs/delete", json!({"paths": []}))
        .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    let too_many: Vec<String> = (0..1001).map(|i| format!("f{i}")).collect();
    let huge = app
        .post_json("/api/v1/fs/delete", json!({ "paths": too_many }))
        .await;
    assert_eq!(huge.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn file_changes_are_audited() {
    let app = app().await;
    app.post_json("/api/v1/fs/mkdir", json!({"name": "New"}))
        .await;
    app.post_json(
        "/api/v1/fs/rename",
        json!({"path": "New", "newName": "Newer"}),
    )
    .await;
    app.post_json(
        "/api/v1/fs/move",
        json!({"paths": ["notes.txt"], "to": "Newer"}),
    )
    .await;
    app.post_json("/api/v1/fs/delete", json!({"paths": ["Newer"]}))
        .await;
    // A batch that changed nothing is not logged.
    app.post_json("/api/v1/fs/delete", json!({"paths": ["gone"]}))
        .await;

    let log = app
        .state
        .db
        .read(|conn| {
            let mut statement = conn.prepare(
                "SELECT action, target, actor_name FROM audit_log
                 WHERE action LIKE 'fs.%' ORDER BY id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .await
        .unwrap();
    let actions: Vec<(&str, &str)> = log
        .iter()
        .map(|(a, t, _)| (a.as_str(), t.as_str()))
        .collect();
    assert_eq!(
        actions,
        [
            ("fs.mkdir", "New"),
            ("fs.rename", "New"),
            ("fs.move", "Newer"),
            ("fs.delete", "Newer"),
        ]
    );
    assert!(log.iter().all(|(_, _, actor)| actor == common::ADMIN_NAME));
}

// ---------------------------------------------------------- permissions ---

#[tokio::test]
async fn each_file_change_needs_its_own_permission() {
    let app = app().await;
    let nothing = user(&app, "viewer", Permissions::NONE).await;
    let rename_only = user(
        &app,
        "renamer",
        Permissions {
            rename: true,
            ..Permissions::NONE
        },
    )
    .await;

    let requests = [
        ("/api/v1/fs/mkdir", json!({"name": "X"})),
        (
            "/api/v1/fs/rename",
            json!({"path": "notes.txt", "newName": "n.txt"}),
        ),
        ("/api/v1/fs/move", json!({"paths": ["n.txt"], "to": "Docs"})),
        ("/api/v1/fs/delete", json!({"paths": ["Docs"]})),
    ];
    for (uri, body) in &requests {
        let response = post_as(&app, &nothing, uri, body.clone()).await;
        assert_eq!(response.status, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(error_code(&response), "forbidden");
    }
    // Everyone may read.
    assert_eq!(
        get_as(&app, &nothing, "/api/v1/fs/list").await.status,
        StatusCode::OK
    );

    let statuses: Vec<StatusCode> = {
        let mut statuses = Vec::new();
        for (uri, body) in &requests {
            statuses.push(post_as(&app, &rename_only, uri, body.clone()).await.status);
        }
        statuses
    };
    assert_eq!(
        statuses,
        [
            StatusCode::FORBIDDEN,
            StatusCode::OK,
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN
        ]
    );
    assert!(storage(&app).join("n.txt").exists());
    assert!(storage(&app).join("Docs").exists());
}

#[tokio::test]
async fn visitors_get_only_the_public_permissions() {
    let app = app().await;
    // Public access off: log in first.
    let closed = get_as(&app, "", "/api/v1/fs/list").await;
    assert_eq!(closed.status, StatusCode::UNAUTHORIZED);

    enable_public(
        &app,
        Permissions {
            upload: true,
            ..Permissions::NONE
        },
    )
    .await;
    assert_eq!(
        get_as(&app, "", "/api/v1/fs/list").await.status,
        StatusCode::OK
    );
    let created = post_as(&app, "", "/api/v1/fs/mkdir", json!({"name": "Drop"})).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let delete = post_as(&app, "", "/api/v1/fs/delete", json!({"paths": ["Drop"]})).await;
    assert_eq!(delete.status, StatusCode::FORBIDDEN);
    assert_eq!(delete.json()["error"]["message"], "Log in to delete items.");

    // Anonymous changes are audited without a name.
    let actor: Option<String> = app
        .state
        .db
        .read(|conn| {
            conn.query_row(
                "SELECT actor_name FROM audit_log WHERE action = 'fs.mkdir'",
                [],
                |row| row.get(0),
            )
        })
        .await
        .unwrap();
    assert_eq!(actor, None);
}

#[tokio::test]
async fn read_only_mode_blocks_changes_except_for_admins() {
    let app = app().await;
    let cookie = user(&app, "bob", Permissions::ALL).await;
    set_bool(&app, settings::READ_ONLY, true).await;

    let refused = post_as(&app, &cookie, "/api/v1/fs/mkdir", json!({"name": "X"})).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(
        refused.json()["error"]["message"],
        "The storage is in read-only mode."
    );
    let me = get_as(&app, &cookie, "/api/v1/me").await.json();
    assert_eq!(me["readOnly"], true);
    assert_eq!(
        me["permissions"],
        json!({"upload": false, "rename": false, "move": false, "delete": false})
    );

    let admin = app
        .post_json("/api/v1/fs/mkdir", json!({"name": "X"}))
        .await;
    assert_eq!(admin.status, StatusCode::CREATED);
    let me = app.get("/api/v1/me").await.json();
    assert_eq!(me["permissions"]["delete"], true);
}

// --------------------------------------------------------------- search ---

#[tokio::test]
async fn search_api_streams_matches() {
    let app = app().await;
    fs::create_dir_all(storage(&app).join("Docs/Old Reports")).unwrap();
    fs::write(storage(&app).join("Docs/Old Reports/report-2019.pdf"), "x").unwrap();
    fs::write(storage(&app).join(".git/report"), "x").unwrap();

    let response = app.get("/api/v1/fs/search?q=REPORT").await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    assert_eq!(
        response.content_type.as_deref(),
        Some("application/x-ndjson")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let lines = ndjson(&response);
    let hits: Vec<&str> = lines
        .iter()
        .filter_map(|line| line["hit"]["path"].as_str())
        .collect();
    assert_eq!(
        hits,
        [
            "Docs/Old Reports",
            "Docs/Old Reports/report-2019.pdf",
            "Docs/report.pdf"
        ]
    );
    assert_eq!(lines[1]["hit"]["type"], "file");
    assert_eq!(lines[1]["hit"]["name"], "report-2019.pdf");
    let done = &lines.last().unwrap()["done"];
    assert_eq!(done["truncated"], Value::Null);
    assert!(done["visited"].as_u64().unwrap() >= 6);

    // All terms must match; the search can start in a folder.
    let narrowed = ndjson(&app.get("/api/v1/fs/search?q=report+2019&path=Docs").await);
    assert_eq!(narrowed.len(), 2);
    // Admins can include hidden items.
    let hidden = ndjson(&app.get("/api/v1/fs/search?q=report&hidden=1").await);
    assert_eq!(hidden[0]["hit"]["path"], ".git/report");

    assert_eq!(
        app.get("/api/v1/fs/search?q=%20").await.status,
        StatusCode::BAD_REQUEST
    );
    let long = format!("/api/v1/fs/search?q={}", "a".repeat(201));
    assert_eq!(app.get(&long).await.status, StatusCode::BAD_REQUEST);
    let missing = app.get("/api/v1/fs/search?q=a&path=nope").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&missing), "not_found");
}
