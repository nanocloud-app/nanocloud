//! The signed-in user's own account: preferences (stored on the server,
//! surviving restarts), password change and own sessions.

mod common;

use axum::http::StatusCode;
use common::{ADMIN_NAME, ADMIN_PASSWORD, TestApp};
use nanocloud::{db::users::Role, perms::Permissions};
use serde_json::json;

#[tokio::test]
async fn preferences_are_saved_and_survive_a_restart() {
    let app = TestApp::new().with_admin().await;
    assert_eq!(app.get("/api/v1/me/preferences").await.json(), json!({}));
    assert_eq!(app.get("/api/v1/me").await.json()["preferences"], json!({}));

    let saved = app
        .call(
            "PUT",
            "/api/v1/me/preferences",
            Some(json!({ "theme": "dark", "sort": "size-desc" })),
            None,
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    // A second change keeps the first.
    let merged = app
        .call(
            "PUT",
            "/api/v1/me/preferences",
            Some(json!({ "viewMode": "list", "showHidden": true })),
            None,
        )
        .await
        .json();
    let expected =
        json!({ "theme": "dark", "viewMode": "list", "sort": "size-desc", "showHidden": true });
    assert_eq!(merged, expected);

    let app = app.restart();
    assert_eq!(app.get("/api/v1/me/preferences").await.json(), expected);
    // `/me` carries them, so a page can apply them without a second request
    // (and a fresh login on another browser gets them too).
    assert_eq!(app.get("/api/v1/me").await.json()["preferences"], expected);
    let login = app.login(common::ADMIN_NAME, ADMIN_PASSWORD).await;
    assert_eq!(login.json()["preferences"], expected);

    for bad in [
        json!({ "theme": "pink" }),
        json!({ "fontSize": 12 }),
        json!({ "sort": "name" }),
    ] {
        let refused = app
            .call("PUT", "/api/v1/me/preferences", Some(bad.clone()), None)
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn visitors_cannot_save_preferences() {
    let app = TestApp::new().with_admin().await;
    app.call(
        "PATCH",
        "/api/v1/admin/settings",
        Some(json!({ "publicEnabled": true })),
        None,
    )
    .await;

    // The public visitor keeps preferences in the browser only.
    let me = app.call("GET", "/api/v1/me", None, Some("")).await.json();
    assert_eq!(me["principal"], "public");
    assert_eq!(me["preferences"], serde_json::Value::Null);
    let refused = app
        .call(
            "PUT",
            "/api/v1/me/preferences",
            Some(json!({ "theme": "dark" })),
            Some(""),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

    // Hidden items are for admins: the flag is not stored for others.
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;
    let saved = app
        .call(
            "PUT",
            "/api/v1/me/preferences",
            Some(json!({ "theme": "light", "showHidden": true })),
            Some(&bob),
        )
        .await
        .json();
    assert_eq!(saved, json!({ "theme": "light" }));
}

#[tokio::test]
async fn changing_the_password_signs_out_other_devices() {
    let app = TestApp::new().with_admin().await;
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;
    let other_device = app
        .login("bob", "bob-password")
        .await
        .session_cookie()
        .unwrap();
    let change = |current: &str, new: &str| {
        app.call(
            "POST",
            "/api/v1/me/password",
            Some(json!({ "current": current, "new": new })),
            Some(&bob),
        )
    };

    let wrong = change("not-my-password", "new-password-1").await;
    assert_eq!(
        wrong.status,
        StatusCode::FORBIDDEN,
        "not 401: still signed in"
    );
    let short = change("bob-password", "short").await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST);

    let changed = change("bob-password", "new-password-1").await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.text());
    // This device stays signed in, the other does not.
    assert_eq!(
        app.call("GET", "/api/v1/me", None, Some(&bob)).await.status,
        StatusCode::OK
    );
    let other = app
        .call("GET", "/api/v1/me", None, Some(&other_device))
        .await;
    assert_eq!(other.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login("bob", "bob-password").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.login("bob", "new-password-1").await.status,
        StatusCode::OK
    );

    let log = app
        .get("/api/v1/admin/audit?action=password.change")
        .await
        .json();
    assert_eq!(log["entries"][0]["actor"], "bob");
    assert_eq!(log["entries"][0]["detail"]["sessionsRevoked"], 1);
}

#[tokio::test]
async fn wrong_current_password_attempts_are_throttled() {
    let app = TestApp::new().with_admin().await;
    let mut last = StatusCode::OK;
    for _ in 0..20 {
        last = app
            .post_json(
                "/api/v1/me/password",
                json!({ "current": "guess", "new": "new-password-1" }),
            )
            .await
            .status;
        if last == StatusCode::TOO_MANY_REQUESTS {
            break;
        }
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn failed_logins_do_not_block_a_signed_in_password_change() {
    let app = TestApp::new().with_admin().await;
    for _ in 0..5 {
        app.login(ADMIN_NAME, "guess-guess").await;
    }
    let blocked = app.login(ADMIN_NAME, "guess-guess").await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);

    let response = app
        .post_json(
            "/api/v1/me/password",
            json!({ "current": ADMIN_PASSWORD, "new": "new-password-1" }),
        )
        .await;
    assert_eq!(
        response.status,
        StatusCode::NO_CONTENT,
        "{}",
        response.text()
    );
}

#[tokio::test]
async fn users_can_list_and_revoke_their_own_sessions() {
    let app = TestApp::new().with_admin().await;
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;
    let laptop = app
        .login("bob", "bob-password")
        .await
        .session_cookie()
        .unwrap();
    let phone = app
        .login("bob", "bob-password")
        .await
        .session_cookie()
        .unwrap();

    let list = app
        .call("GET", "/api/v1/me/sessions", None, Some(&bob))
        .await
        .json();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 3, "only bob's own sessions");
    assert!(list.iter().all(|s| s["username"] == "bob"));
    assert_eq!(list.iter().filter(|s| s["current"] == true).count(), 1);

    // Revoke the laptop by its ID (found from the laptop's own listing).
    let laptop_id = {
        let list = app
            .call("GET", "/api/v1/me/sessions", None, Some(&laptop))
            .await
            .json();
        let own = list
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["current"] == true)
            .unwrap()
            .clone();
        own["id"].as_str().unwrap().to_owned()
    };
    let uri = format!("/api/v1/me/sessions/{laptop_id}");
    assert_eq!(
        app.call("DELETE", &uri, None, Some(&bob)).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.call("GET", "/api/v1/me", None, Some(&laptop))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );

    // Other users' sessions cannot be revoked as one's own.
    let admin_sessions = app.get("/api/v1/me/sessions").await.json();
    let admin_id = admin_sessions[0]["id"].as_str().unwrap();
    let refused = app
        .call(
            "DELETE",
            &format!("/api/v1/me/sessions/{admin_id}"),
            None,
            Some(&bob),
        )
        .await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);

    // "Sign out everywhere else."
    let revoked = app
        .call("DELETE", "/api/v1/me/sessions", None, Some(&bob))
        .await
        .json();
    assert_eq!(revoked["revoked"], 1, "the phone");
    assert_eq!(
        app.call("GET", "/api/v1/me", None, Some(&phone))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );

    // Revoking the current session logs out and clears the cookie.
    let list = app
        .call("GET", "/api/v1/me/sessions", None, Some(&bob))
        .await
        .json();
    let own = list[0]["id"].as_str().unwrap();
    let out = app
        .call(
            "DELETE",
            &format!("/api/v1/me/sessions/{own}"),
            None,
            Some(&bob),
        )
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(out.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(
        app.call("GET", "/api/v1/me", None, Some(&bob)).await.status,
        StatusCode::UNAUTHORIZED
    );
}
