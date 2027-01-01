//! The admin console API: access control, account management (including
//! the last-admin guard), runtime settings, sessions, overview and audit.

mod common;

use std::time::Duration;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use common::{ADMIN_NAME, TestApp, TestResponse};
use nanocloud::{db::users::Role, perms::Permissions};
use serde_json::{Value, json};

/// Every admin endpoint, with a body that would be valid for an admin.
fn admin_routes() -> Vec<(&'static str, &'static str, Option<Value>)> {
    vec![
        ("GET", "/api/v1/admin/users", None),
        (
            "POST",
            "/api/v1/admin/users",
            Some(json!({ "username": "mallory" })),
        ),
        (
            "PATCH",
            "/api/v1/admin/users/1",
            Some(json!({ "disabled": true })),
        ),
        ("DELETE", "/api/v1/admin/users/1", None),
        ("POST", "/api/v1/admin/users/1/password", Some(json!({}))),
        ("DELETE", "/api/v1/admin/users/1/sessions", None),
        ("GET", "/api/v1/admin/sessions", None),
        ("DELETE", "/api/v1/admin/sessions/00", None),
        ("GET", "/api/v1/admin/settings", None),
        (
            "PATCH",
            "/api/v1/admin/settings",
            Some(json!({ "readOnly": true })),
        ),
        ("GET", "/api/v1/admin/overview", None),
        ("GET", "/api/v1/admin/audit", None),
        ("GET", "/api/v1/admin/backup", None),
        ("POST", "/api/v1/admin/restore/check", None),
        ("POST", "/api/v1/admin/restore", None),
    ]
}

/// The ID of the account named `name`, as listed to an admin.
async fn user_id(app: &TestApp, name: &str) -> i64 {
    let users = app.get("/api/v1/admin/users").await.json();
    users
        .as_array()
        .unwrap()
        .iter()
        .find(|user| user["username"] == name)
        .unwrap_or_else(|| panic!("no user {name}"))["id"]
        .as_i64()
        .unwrap()
}

#[tokio::test]
async fn admin_routes_refuse_users_and_visitors() {
    let app = TestApp::new().with_admin().await;
    let user = app.user_session("bob", Role::User, Permissions::ALL).await;
    // Public access on: the anonymous visitor is a principal, but still no
    // admin.
    let enabled = app
        .call(
            "PATCH",
            "/api/v1/admin/settings",
            Some(json!({ "publicEnabled": true, "publicPermissions": Permissions::ALL })),
            None,
        )
        .await;
    assert_eq!(enabled.status, StatusCode::OK, "{}", enabled.text());

    for (method, uri, body) in admin_routes() {
        let as_user = app.call(method, uri, body.clone(), Some(&user)).await;
        assert_eq!(
            as_user.status,
            StatusCode::FORBIDDEN,
            "{method} {uri} as a user"
        );
        assert_eq!(as_user.json()["error"]["code"], "forbidden");

        let anonymous = app.call(method, uri, body, Some("")).await;
        assert_eq!(
            anonymous.status,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} anonymously"
        );
    }
    // Nothing was changed by the refused requests.
    let users = app.get("/api/v1/admin/users").await.json();
    assert_eq!(users.as_array().unwrap().len(), 2);
    assert_eq!(
        app.get("/api/v1/admin/settings").await.json()["readOnly"],
        false
    );
}

#[tokio::test]
async fn the_last_admin_cannot_be_demoted_disabled_or_deleted() {
    let app = TestApp::new().with_admin().await;
    let me = user_id(&app, ADMIN_NAME).await;
    let uri = format!("/api/v1/admin/users/{me}");

    for change in [json!({ "role": "user" }), json!({ "disabled": true })] {
        let refused = app.call("PATCH", &uri, Some(change.clone()), None).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{change}");
    }
    let refused = app.call("DELETE", &uri, None, None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    let still = app.get("/api/v1/me").await.json();
    assert_eq!(still["principal"], "admin");
    assert_eq!(still["user"]["disabled"], false);

    // With a second admin, the first can be removed by the second.
    let second = app
        .user_session("second", Role::Admin, Permissions::NONE)
        .await;
    let deleted = app.call("DELETE", &uri, None, Some(&second)).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.text());
    // And the second, now the last, cannot remove themselves.
    let second_id = {
        let me = app.call("GET", "/api/v1/me", None, Some(&second)).await;
        me.json()["user"]["id"].as_i64().unwrap()
    };
    let refused = app
        .call(
            "DELETE",
            &format!("/api/v1/admin/users/{second_id}"),
            None,
            Some(&second),
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn user_permission_changes_apply_immediately() {
    let app = TestApp::new().with_admin().await;
    std::fs::write(app.state.storage.root().join("doomed.txt"), "x").unwrap();
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;
    let bob_id = user_id(&app, "bob").await;
    let delete = || {
        app.call(
            "POST",
            "/api/v1/fs/delete",
            Some(json!({ "paths": ["doomed.txt"] })),
            Some(&bob),
        )
    };

    assert_eq!(delete().await.status, StatusCode::FORBIDDEN);

    let granted = app
        .call(
            "PATCH",
            &format!("/api/v1/admin/users/{bob_id}"),
            Some(json!({ "permissions": { "upload": false, "rename": false, "move": false, "delete": true } })),
            None,
        )
        .await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.text());
    assert_eq!(granted.json()["permissions"]["delete"], true);

    // Same session, no new login.
    let me = app.call("GET", "/api/v1/me", None, Some(&bob)).await.json();
    assert_eq!(me["permissions"]["delete"], true);
    let deleted = delete().await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.text());

    // Promotion to admin is just as immediate.
    app.call(
        "PATCH",
        &format!("/api/v1/admin/users/{bob_id}"),
        Some(json!({ "role": "admin" })),
        None,
    )
    .await;
    let users = app
        .call("GET", "/api/v1/admin/users", None, Some(&bob))
        .await;
    assert_eq!(users.status, StatusCode::OK);

    // Disabling ends the user's sessions.
    let disabled = app
        .call(
            "PATCH",
            &format!("/api/v1/admin/users/{bob_id}"),
            Some(json!({ "disabled": true })),
            None,
        )
        .await;
    assert_eq!(disabled.status, StatusCode::OK);
    let me = app.call("GET", "/api/v1/me", None, Some(&bob)).await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn admin_can_create_rename_reset_and_delete_accounts() {
    let app = TestApp::new().with_admin().await;

    // Default permissions apply when none are given.
    app.call(
        "PATCH",
        "/api/v1/admin/settings",
        Some(json!({ "defaultUserPermissions": { "upload": true, "rename": true, "move": false, "delete": false } })),
        None,
    )
    .await;
    let created = app
        .post_json("/api/v1/admin/users", json!({ "username": " carol " }))
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    let body = created.json();
    assert_eq!(body["user"]["username"], "carol", "trimmed");
    assert_eq!(body["user"]["role"], "user");
    assert_eq!(body["user"]["permissions"]["rename"], true);
    let generated = body["generatedPassword"].as_str().unwrap().to_owned();
    let id = body["user"]["id"].as_i64().unwrap();

    let carol = app.login("carol", &generated).await;
    assert_eq!(carol.status, StatusCode::OK);
    let carol = carol.session_cookie().unwrap();

    // Taken names (in any case) and invalid ones are refused.
    let taken = app
        .post_json(
            "/api/v1/admin/users",
            json!({ "username": "CAROL", "password": "long-enough" }),
        )
        .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    for bad in [
        json!({ "username": "no spaces" }),
        json!({ "username": "dave", "password": "short" }),
        json!({ "username": "dave", "role": "root" }),
        json!({ "username": "dave", "colour": "blue" }),
    ] {
        let refused = app.post_json("/api/v1/admin/users", bad.clone()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Rename: the user logs in with the new name.
    let renamed = app
        .call(
            "PATCH",
            &format!("/api/v1/admin/users/{id}"),
            Some(json!({ "username": "caroline" })),
            None,
        )
        .await;
    assert_eq!(renamed.json()["username"], "caroline");

    // A password reset ends every session of the user.
    let reset = app
        .post_json(
            &format!("/api/v1/admin/users/{id}/password"),
            json!({ "password": "brand-new-password" }),
        )
        .await;
    assert_eq!(reset.status, StatusCode::OK, "{}", reset.text());
    assert!(reset.json().get("generatedPassword").is_none());
    let old_session = app.call("GET", "/api/v1/me", None, Some(&carol)).await;
    assert_eq!(old_session.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login("caroline", &generated).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.login("caroline", "brand-new-password").await.status,
        StatusCode::OK
    );

    let deleted = app
        .call("DELETE", &format!("/api/v1/admin/users/{id}"), None, None)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let again = app
        .call("DELETE", &format!("/api/v1/admin/users/{id}"), None, None)
        .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    let not_a_number = app
        .call("DELETE", "/api/v1/admin/users/abc", None, None)
        .await;
    assert_eq!(not_a_number.status, StatusCode::NOT_FOUND);
    assert_eq!(not_a_number.json()["error"]["code"], "not_found");

    // Everything above is in the audit log.
    let log = app.get("/api/v1/admin/audit?action=user").await.json();
    let actions: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["user.delete", "user.update", "user.create"]);
    let resets = app
        .get("/api/v1/admin/audit?action=password.reset")
        .await
        .json();
    assert_eq!(resets["entries"][0]["target"], "caroline");
    assert_eq!(resets["entries"][0]["actor"], ADMIN_NAME);
}

#[tokio::test]
async fn admin_settings_are_validated_and_apply_immediately() {
    let app = TestApp::new().with_admin().await;
    let defaults = app.get("/api/v1/admin/settings").await.json();
    assert_eq!(defaults["publicEnabled"], false);
    assert_eq!(defaults["uploadStaleHours"], 24);
    assert_eq!(defaults["auditRetentionDays"], 90);
    assert_eq!(defaults["updateCheck"], true);

    let anonymous = app.call("GET", "/api/v1/fs/list", None, Some("")).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let changed = app
        .call(
            "PATCH",
            "/api/v1/admin/settings",
            Some(json!({ "publicEnabled": true, "uploadMaxSize": 1000 })),
            None,
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    let changed = changed.json();
    assert_eq!(changed["publicEnabled"], true);
    assert_eq!(changed["uploadMaxSize"], 1000);
    assert_eq!(changed["uploadStaleHours"], 24, "untouched");

    let anonymous = app.call("GET", "/api/v1/fs/list", None, Some("")).await;
    assert_eq!(anonymous.status, StatusCode::OK);

    // The upload size limit applies to the next upload.
    let too_big = app
        .post_json(
            "/api/v1/uploads",
            json!({ "path": "", "name": "big.bin", "size": 5000, "fingerprint": "f" }),
        )
        .await;
    assert_eq!(
        too_big.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        too_big.text()
    );

    for bad in [
        json!({ "uploadStaleHours": 0 }),
        json!({ "auditRetentionDays": 100_000 }),
        json!({ "readOnly": "yes" }),
        json!({ "readonly": true }),
    ] {
        let refused = app
            .call("PATCH", "/api/v1/admin/settings", Some(bad.clone()), None)
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    let log = app.get("/api/v1/admin/audit?action=settings").await.json();
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "refused changes are not logged");
    assert_eq!(
        entries[0]["detail"],
        json!({ "publicEnabled": true, "uploadMaxSize": 1000 })
    );
}

#[tokio::test]
async fn admin_can_list_and_end_any_session() {
    let app = TestApp::new().with_admin().await;
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;

    let sessions = app.get("/api/v1/admin/sessions").await.json();
    let sessions = sessions.as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let own = sessions.iter().find(|s| s["current"] == true).unwrap();
    assert_eq!(own["username"], ADMIN_NAME);
    let bobs = sessions.iter().find(|s| s["username"] == "bob").unwrap();
    let bobs_id = bobs["id"].as_str().unwrap();

    let revoked = app
        .call(
            "DELETE",
            &format!("/api/v1/admin/sessions/{bobs_id}"),
            None,
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let bob_now = app.call("GET", "/api/v1/me", None, Some(&bob)).await;
    assert_eq!(bob_now.status, StatusCode::UNAUTHORIZED);

    let gone = app
        .call(
            "DELETE",
            &format!("/api/v1/admin/sessions/{bobs_id}"),
            None,
            None,
        )
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let junk = app
        .call("DELETE", "/api/v1/admin/sessions/xyz", None, None)
        .await;
    assert_eq!(junk.status, StatusCode::NOT_FOUND);

    // Signing a user out everywhere.
    let bob = app
        .login("bob", "bob-password")
        .await
        .session_cookie()
        .unwrap();
    let bob_id = user_id(&app, "bob").await;
    let revoked = app
        .call(
            "DELETE",
            &format!("/api/v1/admin/users/{bob_id}/sessions"),
            None,
            None,
        )
        .await;
    assert_eq!(revoked.json()["revoked"], 1);
    let bob_now = app.call("GET", "/api/v1/me", None, Some(&bob)).await;
    assert_eq!(bob_now.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn admin_overview_and_audit_log_paging() {
    let app = TestApp::new().with_admin().await;
    app.user_session("bob", Role::User, Permissions::NONE).await;

    let overview = app.get("/api/v1/admin/overview").await;
    assert_eq!(overview.status, StatusCode::OK);
    let overview = overview.json();
    assert_eq!(overview["version"], env!("CARGO_PKG_VERSION"));
    assert!(overview["uptimeSeconds"].as_i64().unwrap() >= 0);
    assert_eq!(
        overview["users"],
        json!({ "total": 2, "admins": 1, "disabled": 0 })
    );
    assert_eq!(overview["activeSessions"], 2);
    assert_eq!(
        overview["uploads"],
        json!({ "count": 0, "reservedBytes": 0 })
    );
    assert!(overview["disk"]["totalBytes"].as_u64().unwrap() > 0);

    // Setup, then bob's login: two entries, paged one at a time.
    let first = app.get("/api/v1/admin/audit?limit=1").await.json();
    assert_eq!(first["entries"][0]["action"], "login.ok");
    assert_eq!(first["entries"][0]["actor"], "bob");
    let before = first["nextBefore"].as_i64().unwrap();
    let second = app
        .get(&format!("/api/v1/admin/audit?limit=1&before={before}"))
        .await
        .json();
    assert_eq!(second["entries"][0]["action"], "setup");
    let next = second["nextBefore"].as_i64().unwrap();
    let last = app
        .get(&format!("/api/v1/admin/audit?limit=1&before={next}"))
        .await
        .json();
    assert_eq!(last["entries"], json!([]));
    assert_eq!(last["nextBefore"], Value::Null);

    let logins = app.get("/api/v1/admin/audit?action=login").await.json();
    assert_eq!(logins["entries"].as_array().unwrap().len(), 1);
    for bad in ["action=x%25", "action=Login", "limit=many", "colour=1"] {
        let refused = app.get(&format!("/api/v1/admin/audit?{bad}")).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

/// `POST` with `bytes` as the raw body.
async fn post_bytes(
    app: &TestApp,
    uri: &str,
    bytes: &[u8],
    extra: &[(&str, &str)],
) -> TestResponse {
    let mut request = Request::post(uri).header(header::CONTENT_LENGTH, bytes.len());
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    app.send(request.body(Body::from(bytes.to_vec())).unwrap())
        .await
}

/// `POST /api/v1/admin/restore` of `bytes`, confirmed with `password`.
async fn post_restore(app: &TestApp, bytes: &[u8], password: &str) -> TestResponse {
    let password = BASE64.encode(password);
    let extra = [("x-current-password", password.as_str())];
    post_bytes(app, "/api/v1/admin/restore", bytes, &extra).await
}

/// An admin downloads a backup, checks it, and restores it: the server
/// restarts on the backup's data, with every session ended.
#[tokio::test]
async fn a_backup_is_downloaded_checked_and_restored() {
    let app = TestApp::new().with_admin().await;
    let response = app.get("/api/v1/admin/backup").await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    assert_eq!(response.content_type.as_deref(), Some("application/zip"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let disposition = response.header("content-disposition").unwrap();
    assert!(
        disposition.starts_with("attachment; filename=\"nanocloud-backup-"),
        "{disposition}"
    );
    let backup = response.body.to_vec();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&backup)).unwrap();
    let mut names: Vec<String> = zip
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["config.toml", "manifest.json", "nanocloud.db"]);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json").unwrap()).unwrap();
    assert_eq!(
        manifest["origin"],
        json!({ "via": "admin", "user": ADMIN_NAME })
    );
    // Nothing is left behind in backups/.
    let left: Vec<_> = std::fs::read_dir(app.data_dir().join("backups"))
        .unwrap()
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // Made after the backup: gone after the restore.
    app.user_session("bob", Role::User, Permissions::ALL).await;

    let response = post_bytes(&app, "/api/v1/admin/restore/check", &backup, &[]).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    let summary = response.json();
    // The backup holds a config.toml, but a restore over the API keeps the
    // current one.
    assert_eq!(summary["replacesConfig"], false);
    assert_eq!(summary["manifest"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(summary["schemaFrom"], summary["schemaTo"]);
    assert!(summary["warnings"].is_array());
    user_id(&app, "bob").await;

    let response = post_restore(&app, &backup, common::ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text());
    assert_eq!(response.json()["replacesConfig"], false);
    let response = post_restore(&app, &backup, common::ADMIN_PASSWORD).await;
    assert_eq!(response.status, StatusCode::CONFLICT, "{}", response.text());
    assert_eq!(
        response.json()["error"]["message"],
        "A restore is already under way."
    );

    let mut app = app.restart_with_restore();
    // Every session ended, the admin's too.
    assert_eq!(
        app.get("/api/v1/admin/users").await.status,
        StatusCode::UNAUTHORIZED
    );
    let response = app.login(ADMIN_NAME, common::ADMIN_PASSWORD).await;
    app.cookie = response.session_cookie();
    let users = app.get("/api/v1/admin/users").await.json();
    assert_eq!(users.as_array().unwrap().len(), 1, "{users}");
    let audit = app
        .get("/api/v1/admin/audit?action=backup.restore")
        .await
        .json();
    let entry = &audit["entries"][0];
    assert_eq!(entry["actor"], ADMIN_NAME, "{audit}");
    assert_eq!(entry["target"], "upload");
    assert!(!app.data_dir().join("restore").exists());
    let safety: Vec<_> = std::fs::read_dir(app.data_dir().join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        safety.len() == 1 && safety[0].starts_with("pre-restore-"),
        "{safety:?}"
    );
}

/// `config.toml` holds host settings, which an admin of the application
/// must not change: a restore over the API leaves it as it is.
#[tokio::test]
async fn a_restore_over_the_api_keeps_the_current_config() {
    let app = TestApp::new().with_admin().await;
    let config = app.data_dir().join("config.toml");
    let storage = app.state.config.storage_dir.clone();
    // The backup's copy moves the storage and changes the network settings.
    std::fs::write(
        &config,
        "storage_dir = \"elsewhere\"\ntrusted_proxies = [\"0.0.0.0/0\"]\nport = 9000\n",
    )
    .unwrap();
    let backup = app.get("/api/v1/admin/backup").await.body.to_vec();
    let current = "port = 9100\n";
    std::fs::write(&config, current).unwrap();

    // Asking for the backup's copy changes nothing.
    for uri in [
        "/api/v1/admin/restore/check?keepConfig=false",
        "/api/v1/admin/restore?keepConfig=false",
    ] {
        let password = BASE64.encode(common::ADMIN_PASSWORD);
        let extra = [("x-current-password", password.as_str())];
        let response = post_bytes(&app, uri, &backup, &extra).await;
        assert!(response.status.is_success(), "{}", response.text());
        assert_eq!(response.json()["replacesConfig"], false, "{uri}");
    }

    let app = app.restart_with_restore();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), current);
    assert_eq!(app.state.config.storage_dir, storage);
}

/// A restore needs the password of the admin asking, not only their
/// session, and wrong guesses are throttled.
#[tokio::test]
async fn a_restore_needs_the_admins_password() {
    let app = TestApp::new().with_admin().await;
    // Another admin, whose password no plain header could carry unchanged.
    let other_password = " pässword of the other admin ";
    app.create_user("root", other_password, Role::Admin, Permissions::ALL)
        .await;
    let backup = app.get("/api/v1/admin/backup").await.body.to_vec();
    let refused = |response: TestResponse, status: StatusCode| {
        assert_eq!(response.status, status, "{}", response.text());
        assert!(!app.state.lifecycle.is_restoring());
        assert!(!app.data_dir().join("restore").exists());
    };

    let response = post_bytes(&app, "/api/v1/admin/restore", &backup, &[]).await;
    refused(response, StatusCode::BAD_REQUEST);
    let not_base64 = [("x-current-password", common::ADMIN_PASSWORD)];
    let response = post_bytes(&app, "/api/v1/admin/restore", &backup, &not_base64).await;
    refused(response, StatusCode::BAD_REQUEST);
    // Not even another admin's.
    let response = post_restore(&app, &backup, other_password).await;
    assert_eq!(
        response.json()["error"]["message"],
        "The current password is wrong."
    );
    refused(response, StatusCode::FORBIDDEN);
    for _ in 0..4 {
        let response = post_restore(&app, &backup, "wrong-password").await;
        refused(response, StatusCode::FORBIDDEN);
    }
    // Out of attempts, even with the right one.
    let response = post_restore(&app, &backup, common::ADMIN_PASSWORD).await;
    refused(response, StatusCode::TOO_MANY_REQUESTS);

    let root = app.login("root", other_password).await.session_cookie();
    let password = BASE64.encode(other_password);
    let extra = [
        ("cookie", root.as_deref().unwrap()),
        ("x-current-password", password.as_str()),
    ];
    let response = post_bytes(&app, "/api/v1/admin/restore", &backup, &extra).await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text());
}

#[tokio::test]
async fn restoring_a_file_that_is_not_a_backup_is_refused() {
    let app = TestApp::new().with_admin().await;
    let response = post_restore(&app, b"not a backup", common::ADMIN_PASSWORD).await;
    assert_eq!(
        response.status,
        StatusCode::BAD_REQUEST,
        "{}",
        response.text()
    );
    let message = response.json()["error"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        message.starts_with("The uploaded file is not a NanoCloud backup"),
        "{message}"
    );
    assert!(!app.state.lifecycle.is_restoring());
    assert!(!app.data_dir().join("restore").exists());

    // The body must say how long it is.
    let request = Request::post("/api/v1/admin/restore/check")
        .body(Body::from("x"))
        .unwrap();
    assert_eq!(app.send(request).await.status, StatusCode::BAD_REQUEST);

    // Another site cannot make an admin's browser send one.
    let response = post_bytes(
        &app,
        "/api/v1/admin/restore",
        b"x",
        &[("sec-fetch-site", "cross-site")],
    )
    .await;
    assert_eq!(
        response.status,
        StatusCode::FORBIDDEN,
        "{}",
        response.text()
    );
}

#[tokio::test]
async fn changing_the_upload_expiry_reschedules_the_janitor() {
    let app = TestApp::new().with_admin().await;
    for (change, expected) in [
        (json!({ "readOnly": true }), false),
        (json!({ "uploadStaleHours": 2 }), true),
    ] {
        let saved = app
            .call(
                "PATCH",
                "/api/v1/admin/settings",
                Some(change.clone()),
                None,
            )
            .await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
        // A signal sent earlier is kept until waited for.
        let wait = Duration::from_millis(50);
        let signalled = tokio::time::timeout(wait, app.state.janitor.rescheduled()).await;
        assert_eq!(signalled.is_ok(), expected, "{change}");
    }
}
