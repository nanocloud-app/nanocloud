//! First-run setup, login/logout, sessions, CSRF, throttling, page gating
//! and security headers.

mod common;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use common::{ADMIN_NAME, ADMIN_PASSWORD, TestApp, TestResponse, json_request};
use nanocloud::{
    auth::{accounts, password, principal::SignedIn, session},
    db::{settings, users, users::Role},
    error::AppResult,
    net::Client,
    perms::Permissions,
};
use serde_json::{Value, json};

/// A GET with an explicit cookie (`""` for none).
async fn get_with_cookie(app: &TestApp, uri: &str, cookie: &str) -> TestResponse {
    let request = Request::get(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    app.send(request).await
}

/// A JSON POST with an explicit cookie and extra headers.
async fn post_with(
    app: &TestApp,
    peer: &str,
    uri: &str,
    body: Value,
    headers: &[(&str, &str)],
) -> TestResponse {
    let mut builder = json_request(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(Body::from(body.to_string())).unwrap();
    app.send_from(peer, request).await
}

fn location(response: &TestResponse) -> Option<&str> {
    response.header("location")
}

// ---------------------------------------------------------------- setup ---

#[tokio::test]
async fn setup_requires_the_correct_token() {
    let app = TestApp::new();
    let token = app
        .setup_token
        .clone()
        .expect("a fresh instance issues a token");
    let account =
        |token: &str| json!({ "token": token, "username": "boss", "password": "long-enough" });

    let missing = app.post_json("/api/v1/setup", account("")).await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);
    let wrong = app
        .post_json("/api/v1/setup", account("AAAAAAAAAAAAAAAAAAAAAA"))
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert_eq!(wrong.json()["error"]["code"], "forbidden");

    let ok = app.post_json("/api/v1/setup", account(&token)).await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.text());
    assert_eq!(ok.json()["principal"], "admin");
    assert_eq!(ok.json()["user"]["username"], "boss");
    let cookie = ok.session_cookie().expect("setup logs the admin in");

    let me = get_with_cookie(&app, "/api/v1/me", &cookie).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["user"]["role"], "admin");
}

#[tokio::test]
async fn setup_is_impossible_once_an_admin_exists() {
    let app = TestApp::new();
    let token = app.setup_token.clone().unwrap();
    let app = app.with_admin().await;

    // Not even with the (now consumed) token.
    let again = app
        .post_json(
            "/api/v1/setup",
            json!({ "token": token, "username": "intruder", "password": "long-enough" }),
        )
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    let stored = app
        .state
        .db
        .read(|conn| settings::SETUP_TOKEN_HASH.get(conn))
        .await
        .unwrap();
    assert_eq!(
        stored, None,
        "the token is deleted when the admin is created"
    );
}

#[tokio::test]
async fn setup_rejects_a_bad_username_or_password() {
    let app = TestApp::new();
    let token = app.setup_token.clone().unwrap();
    for (username, password) in [("bad name", "long-enough"), ("ok", "short")] {
        let response = app
            .post_json(
                "/api/v1/setup",
                json!({ "token": token, "username": username, "password": password }),
            )
            .await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{username}");
    }
    let not_json = app
        .send(
            Request::post("/api/v1/setup")
                .body(Body::from("token=x"))
                .unwrap(),
        )
        .await;
    assert_eq!(not_json.status, StatusCode::BAD_REQUEST);
    assert_eq!(not_json.json()["error"]["code"], "bad_request");
}

// --------------------------------------------------------- page gating ---

#[tokio::test]
async fn pages_redirect_to_setup_until_an_admin_exists() {
    let app = TestApp::new();
    for uri in ["/", "/login"] {
        let response = app.get(uri).await;
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{uri}");
        assert_eq!(location(&response), Some("setup"), "{uri}");
    }
    let setup = app.get("/setup").await;
    assert_eq!(setup.status, StatusCode::OK);
    assert!(setup.text().contains("id=\"setupForm\""));
}

#[tokio::test]
async fn after_setup_pages_redirect_to_the_app_or_login() {
    let app = TestApp::new().with_admin().await;

    // Logged in: the file manager; setup and login send you home.
    assert_eq!(app.get("/").await.status, StatusCode::OK);
    for uri in ["/setup", "/login"] {
        let response = app.get(uri).await;
        assert_eq!(location(&response), Some("./"), "{uri}");
    }

    // Anonymous, public access off: the login page.
    let anonymous = get_with_cookie(&app, "/", "").await;
    assert_eq!(location(&anonymous), Some("login"));
    let login = get_with_cookie(&app, "/login", "").await;
    assert_eq!(login.status, StatusCode::OK);
    assert!(login.text().contains("id=\"loginForm\""));
}

#[tokio::test]
async fn account_and_admin_pages_redirect_without_the_right_session() {
    let app = TestApp::new();
    for uri in ["/account", "/admin"] {
        assert_eq!(location(&app.get(uri).await), Some("setup"), "{uri}");
    }

    let app = TestApp::new().with_admin().await;
    // Admins see both pages.
    let admin = app.get("/admin").await;
    assert_eq!(admin.status, StatusCode::OK);
    assert!(admin.text().contains("id=\"createUserForm\""));
    let account = app.get("/account").await;
    assert_eq!(account.status, StatusCode::OK);
    assert!(account.text().contains("id=\"passwordForm\""));

    // Other users have an account page, but no admin console.
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;
    let as_bob = get_with_cookie(&app, "/admin", &bob).await;
    assert_eq!(location(&as_bob), Some("./"));
    assert_eq!(
        get_with_cookie(&app, "/account", &bob).await.status,
        StatusCode::OK
    );

    // Without an account (even with public access on): the login page.
    app.state
        .db
        .write(|tx| settings::PUBLIC_ENABLED.set(tx, &true))
        .await
        .unwrap();
    for uri in ["/account", "/admin"] {
        let anonymous = get_with_cookie(&app, uri, "").await;
        assert_eq!(location(&anonymous), Some("login"), "{uri}");
    }
}

#[tokio::test]
async fn visitors_get_in_only_when_public_access_is_on() {
    let app = TestApp::new().with_admin().await;
    assert_eq!(
        get_with_cookie(&app, "/api/v1/me", "").await.status,
        StatusCode::UNAUTHORIZED
    );

    app.state
        .db
        .write(|tx| {
            settings::PUBLIC_ENABLED.set(tx, &true)?;
            settings::PUBLIC_PERMISSIONS.set(
                tx,
                &Permissions {
                    upload: true,
                    ..Permissions::default()
                },
            )
        })
        .await
        .unwrap();

    let me = get_with_cookie(&app, "/api/v1/me", "").await;
    assert_eq!(me.status, StatusCode::OK);
    let me = me.json();
    assert_eq!(me["principal"], "public");
    assert_eq!(me["user"], Value::Null);
    assert_eq!(
        me["permissions"],
        json!({ "upload": true, "rename": false, "move": false, "delete": false })
    );
    assert_eq!(get_with_cookie(&app, "/", "").await.status, StatusCode::OK);
}

// ------------------------------------------------------- login/logout ---

#[tokio::test]
async fn login_creates_a_session_and_logout_ends_it() {
    let app = TestApp::new().with_admin().await;

    let login = app.login(ADMIN_NAME, ADMIN_PASSWORD).await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.text());
    assert_eq!(login.json()["user"]["username"], ADMIN_NAME);
    let cookie = login.session_cookie().unwrap();
    assert_ne!(
        Some(&cookie),
        app.cookie.as_ref(),
        "each login is a new session"
    );

    // Usernames are case-insensitive.
    assert_eq!(
        app.login("ADMIN", ADMIN_PASSWORD).await.status,
        StatusCode::OK
    );

    let logout = post_with(
        &app,
        common::DEFAULT_PEER,
        "/api/v1/auth/logout",
        json!({}),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT);
    assert!(logout.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(
        get_with_cookie(&app, "/api/v1/me", &cookie).await.status,
        StatusCode::UNAUTHORIZED,
        "the session is gone after logout"
    );
    // Other sessions are unaffected.
    assert_eq!(app.get("/api/v1/me").await.status, StatusCode::OK);
}

#[tokio::test]
async fn wrong_password_and_unknown_user_get_the_same_error() {
    let app = TestApp::new().with_admin().await;
    let wrong_password = app.login(ADMIN_NAME, "not-the-password").await;
    let unknown_user = app.login("nobody", "not-the-password").await;
    for response in [&wrong_password, &unknown_user] {
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        assert_eq!(response.json()["error"]["code"], "invalid_credentials");
        assert!(response.header("set-cookie").is_none());
    }
    assert_eq!(wrong_password.body, unknown_user.body);
}

#[tokio::test]
async fn logging_in_again_replaces_the_session() {
    let app = TestApp::new().with_admin().await;
    let old = app.cookie.clone().unwrap();

    let body = json!({ "username": ADMIN_NAME, "password": ADMIN_PASSWORD });
    let relogin = post_with(
        &app,
        common::DEFAULT_PEER,
        "/api/v1/auth/login",
        body,
        &[("cookie", &old)],
    )
    .await;
    assert_eq!(relogin.status, StatusCode::OK);
    assert_ne!(relogin.session_cookie(), Some(old.clone()));
    assert_eq!(
        get_with_cookie(&app, "/api/v1/me", &old).await.status,
        StatusCode::UNAUTHORIZED,
        "the pre-login session is revoked"
    );
}

#[tokio::test]
async fn disabled_users_are_locked_out() {
    let app = TestApp::new().with_admin().await;
    app.create_user(
        "carol",
        "carol-password",
        Role::User,
        Permissions::default(),
    )
    .await;
    let session = app
        .login("carol", "carol-password")
        .await
        .session_cookie()
        .unwrap();
    let me = get_with_cookie(&app, "/api/v1/me", &session).await.json();
    assert_eq!(me["principal"], "user");
    assert_eq!(me["permissions"]["delete"], false);

    app.state
        .db
        .write(|tx| tx.execute("UPDATE users SET disabled = 1 WHERE username = 'carol'", []))
        .await
        .unwrap();

    assert_eq!(
        get_with_cookie(&app, "/api/v1/me", &session).await.status,
        StatusCode::UNAUTHORIZED,
        "existing sessions stop working"
    );
    let login = app.login("carol", "carol-password").await;
    assert_eq!(login.status, StatusCode::FORBIDDEN);
    assert!(login.session_cookie().is_none());
    // A wrong password does not reveal that the account exists.
    assert_eq!(
        app.login("carol", "wrong-password").await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn failed_and_successful_logins_are_audited() {
    let app = TestApp::new().with_admin().await;
    app.login(ADMIN_NAME, "nope-nope").await;
    app.login(ADMIN_NAME, ADMIN_PASSWORD).await;
    let actions: Vec<String> = app
        .state
        .db
        .read(|conn| {
            conn.prepare("SELECT action FROM audit_log ORDER BY id")?
                .query_map([], |row| row.get(0))?
                .collect()
        })
        .await
        .unwrap();
    assert_eq!(actions, ["setup", "login.fail", "login.ok"]);
}

// ------------------------------------------------------ cookie Secure ---

#[tokio::test]
async fn session_cookie_is_secure_only_over_https() {
    let app = TestApp::new().with_admin().await;
    let body = json!({ "username": ADMIN_NAME, "password": ADMIN_PASSWORD });
    let set_cookie = |response: &TestResponse| response.header("set-cookie").unwrap().to_owned();

    // Plain HTTP from a LAN client: no Secure (the browser would drop it).
    let lan = post_with(
        &app,
        "192.168.1.20:5000",
        "/api/v1/auth/login",
        body.clone(),
        &[],
    )
    .await;
    assert!(!set_cookie(&lan).contains("Secure"));

    // HTTPS terminated by a trusted reverse proxy on loopback.
    let proxied = post_with(
        &app,
        "127.0.0.1:5000",
        "/api/v1/auth/login",
        body.clone(),
        &[
            ("x-forwarded-proto", "https"),
            ("x-forwarded-for", "203.0.113.7"),
        ],
    )
    .await;
    assert!(set_cookie(&proxied).ends_with("; Secure"));

    // The same header from an untrusted client is ignored.
    let spoofed = post_with(
        &app,
        "192.168.1.20:5000",
        "/api/v1/auth/login",
        body,
        &[("x-forwarded-proto", "https")],
    )
    .await;
    assert!(!set_cookie(&spoofed).contains("Secure"));
}

// ---------------------------------------------------------------- CSRF ---

#[tokio::test]
async fn cross_site_posts_are_rejected() {
    let app = TestApp::new().with_admin().await;
    let body = json!({ "username": ADMIN_NAME, "password": ADMIN_PASSWORD });
    let login = |headers: &'static [(&'static str, &'static str)]| {
        post_with(
            &app,
            common::DEFAULT_PEER,
            "/api/v1/auth/login",
            body.clone(),
            headers,
        )
    };

    let cross = login(&[("sec-fetch-site", "cross-site")]).await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
    let foreign = login(&[("origin", "http://evil.example"), ("host", "nas:8080")]).await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);

    let same = login(&[
        ("sec-fetch-site", "same-origin"),
        ("origin", "http://nas:8080"),
        ("host", "nas:8080"),
    ])
    .await;
    assert_eq!(same.status, StatusCode::OK);
    let matching_origin = login(&[("origin", "http://nas:8080"), ("host", "nas:8080")]).await;
    assert_eq!(matching_origin.status, StatusCode::OK);

    // Reads are never blocked. (Each login above rotated the stored session,
    // so use the newest one.)
    let read = app
        .send(
            Request::get("/api/v1/me")
                .header("sec-fetch-site", "cross-site")
                .header(header::COOKIE, matching_origin.session_cookie().unwrap())
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(read.status, StatusCode::OK);
}

// ------------------------------------------------------------ throttle ---

#[tokio::test]
async fn repeated_failed_logins_are_throttled() {
    let app = TestApp::new().with_admin().await;
    for _ in 0..5 {
        assert_eq!(
            app.login(ADMIN_NAME, "guess-guess").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // Now even the right password has to wait.
    let blocked = app.login(ADMIN_NAME, ADMIN_PASSWORD).await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(blocked.json()["error"]["code"], "too_many_requests");
    let retry_after: u64 = blocked.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=300).contains(&retry_after), "{retry_after}");
}

#[tokio::test]
async fn guessing_from_one_address_does_not_lock_others_out() {
    let app = TestApp::new().with_admin().await;
    let guesser = "192.0.2.1:50000";
    for _ in 0..5 {
        app.login_from(guesser, ADMIN_NAME, "guess-guess").await;
    }
    let refused = app.login_from(guesser, ADMIN_NAME, "guess-guess").await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);

    let owner = app
        .login_from("192.0.2.2:50000", ADMIN_NAME, ADMIN_PASSWORD)
        .await;
    assert_eq!(owner.status, StatusCode::OK, "{}", owner.text());
}

#[tokio::test]
async fn the_server_itself_can_log_in_while_many_addresses_guess() {
    let app = TestApp::new().with_admin().await;
    for n in 1..=6 {
        let guesser = format!("192.0.2.{n}:50000");
        for _ in 0..5 {
            let response = app.login_from(&guesser, ADMIN_NAME, "guess-guess").await;
            assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        }
    }
    let elsewhere = app
        .login_from("192.0.2.7:50000", ADMIN_NAME, ADMIN_PASSWORD)
        .await;
    assert_eq!(elsewhere.status, StatusCode::TOO_MANY_REQUESTS);

    // The default peer of these tests is the server itself.
    let local = app.login(ADMIN_NAME, ADMIN_PASSWORD).await;
    assert_eq!(local.status, StatusCode::OK, "{}", local.text());
}

// ---------------------------------------------------- security headers ---

#[tokio::test]
async fn responses_carry_security_headers_and_csp() {
    let app = TestApp::new().with_admin().await;

    let api = app.get("/api/v1/info").await;
    assert_eq!(api.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(api.header("x-frame-options"), Some("DENY"));
    assert_eq!(api.header("referrer-policy"), Some("same-origin"));
    assert_eq!(
        api.header("content-security-policy"),
        Some("default-src 'none'; frame-ancestors 'none'")
    );

    // Each page's CSP allows exactly its inline scripts, by hash.
    for uri in ["/", "/login", "/setup", "/account", "/admin"] {
        let anonymous_setup = TestApp::new();
        let page = match uri {
            "/" | "/account" | "/admin" => app.get(uri).await,
            "/login" => get_with_cookie(&app, uri, "").await,
            _ => anonymous_setup.get(uri).await,
        };
        assert_eq!(page.status, StatusCode::OK, "{uri}");
        let csp = page.header("content-security-policy").unwrap().to_owned();
        assert!(csp.contains("default-src 'self'") && csp.contains("object-src 'none'"));
        assert!(csp.contains("script-src 'self' 'sha256-"), "{uri}: {csp}");
        assert!(csp.contains("frame-ancestors 'none'"), "{uri}: {csp}");
        // Found independently of the server's scanner, which this checks.
        let scripts = page_inline_scripts(page.text());
        assert_eq!(scripts.len(), 2, "{uri}: theme snippet + import map");
        let import_map: serde_json::Value = serde_json::from_str(scripts[1])
            .unwrap_or_else(|err| panic!("{uri}: the import map is not JSON: {err}"));
        assert!(import_map["imports"].is_object(), "{uri}");
        for script in scripts {
            let digest = nanocloud::hash::sha256(script.as_bytes());
            let source = format!("'sha256-{}'", BASE64.encode(digest));
            assert!(csp.contains(&source), "{uri}: {source} missing from {csp}");
        }
    }
}

/// The bodies of a page's inline scripts: the theme snippet (`<script>`)
/// and the import map, in page order, with HTML comments removed first.
fn page_inline_scripts(html: &str) -> Vec<&str> {
    let mut visible = String::new();
    let mut rest = html;
    while let Some(open) = rest.find("<!--") {
        visible.push_str(&rest[..open]);
        let close = rest[open..].find("-->").expect("comment closed") + open;
        // Keep the offsets of `html`: blank out the comment.
        visible.push_str(&" ".repeat(close + 3 - open));
        rest = &rest[close + 3..];
    }
    visible.push_str(rest);

    let mut found = Vec::new();
    for tag in ["<script>", "<script type=\"importmap\">"] {
        let mut from = 0;
        while let Some(at) = visible[from..].find(tag) {
            let start = from + at + tag.len();
            let end = start + visible[start..].find("</script>").expect("script closed");
            found.push((start, &html[start..end]));
            from = end;
        }
    }
    found.sort_by_key(|(start, _)| *start);
    found.into_iter().map(|(_, body)| body).collect()
}

// ------------------------------------------------- changes under a check ---

/// What a password check has in hand when it finishes: the session and the
/// stored hash the password matched.
async fn checked(app: &TestApp, name: &str, cookie: &str) -> (SignedIn, String) {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(header::COOKIE, cookie.parse().unwrap());
    let current = session::authenticate(&app.state.db, &headers)
        .await
        .unwrap()
        .expect("a valid session");
    let name = name.to_owned();
    let (user, hash) = app
        .state
        .db
        .read(move |conn| users::find_for_login(conn, &name))
        .await
        .unwrap()
        .unwrap();
    let signed_in = SignedIn {
        user,
        token_hash: current.token_hash,
    };
    (signed_in, hash)
}

/// The step that stores a changed password, run as late as a test likes.
async fn store_password(
    app: &TestApp,
    signed_in: SignedIn,
    checked: String,
    new: &str,
) -> AppResult<bool> {
    let hash = password::hash(new.to_owned()).await.unwrap();
    app.state
        .db
        .write(move |tx| accounts::change_own_password(tx, &signed_in, None, &checked, &hash))
        .await
}

#[tokio::test]
async fn a_password_change_cannot_replace_a_newer_password() {
    let app = TestApp::new().with_admin().await;
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;

    // Changed once more, by the same session, before the first is stored.
    let (signed_in, hash) = checked(&app, "bob", &bob).await;
    let change = json!({ "current": "bob-password", "new": "the-second-one" });
    let response = app
        .call("POST", "/api/v1/me/password", Some(change), Some(&bob))
        .await;
    assert_eq!(response.status, StatusCode::NO_CONTENT);
    let stored = store_password(&app, signed_in, hash, "the-first-one").await;
    assert!(!stored.unwrap());
    let login = app.login("bob", "the-second-one").await;
    assert_eq!(login.status, StatusCode::OK);

    // Reset by an admin in between, which also ends the session.
    let (signed_in, hash) = checked(&app, "bob", &bob).await;
    let reset = format!("/api/v1/admin/users/{}/password", signed_in.user.id);
    let body = json!({ "password": "set-by-the-owner" });
    let response = app.call("POST", &reset, Some(body), None).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    let refused = store_password(&app, signed_in, hash, "the-attackers").await;
    assert_eq!(refused.unwrap_err().status(), StatusCode::UNAUTHORIZED);
    let login = app.login("bob", "set-by-the-owner").await;
    assert_eq!(login.status, StatusCode::OK);
}

/// The step that ends a login: whether a session is issued to a request that
/// checked the password against `checked`.
async fn log_in(app: &TestApp, user_id: i64, checked: &str) -> bool {
    let checked = checked.to_owned();
    let client = Client {
        ip: None,
        https: false,
    };
    app.state
        .db
        .write(move |tx| session::create_for_login(tx, user_id, &checked, &client, None))
        .await
        .unwrap()
        .is_some()
}

#[tokio::test]
async fn a_login_under_way_does_not_outlive_a_change_to_the_account() {
    let app = TestApp::new().with_admin().await;
    let bob = app.user_session("bob", Role::User, Permissions::NONE).await;
    let (signed_in, hash) = checked(&app, "bob", &bob).await;
    let id = signed_in.user.id;
    let account = format!("/api/v1/admin/users/{id}");
    assert!(log_in(&app, id, &hash).await, "nothing has changed");

    // Disabled meanwhile.
    let disable = json!({ "disabled": true });
    app.call("PATCH", &account, Some(disable), None).await;
    assert!(!log_in(&app, id, &hash).await);
    let enable = json!({ "disabled": false });
    app.call("PATCH", &account, Some(enable), None).await;
    assert!(log_in(&app, id, &hash).await);

    // Reset meanwhile.
    let reset = json!({ "password": "set-by-the-owner" });
    app.call("POST", &format!("{account}/password"), Some(reset), None)
        .await;
    assert!(!log_in(&app, id, &hash).await);

    // Deleted meanwhile, and the ID given to another account.
    app.call("DELETE", &account, None, None).await;
    assert!(!log_in(&app, id, &hash).await);
    app.user_session("eve", Role::User, Permissions::NONE).await;
    let sessions = app.call("GET", "/api/v1/admin/sessions", None, None).await;
    let before = sessions.json().as_array().unwrap().len();
    assert!(!log_in(&app, id, &hash).await);
    let sessions = app.call("GET", "/api/v1/admin/sessions", None, None).await;
    assert_eq!(sessions.json().as_array().unwrap().len(), before);
}
