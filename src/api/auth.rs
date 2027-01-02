//! `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/me`.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::extract::{Json, user_agent};
use crate::{
    auth::{
        Principal, password,
        principal::{CurrentSession, Kind},
        session,
    },
    clock,
    db::{
        audit::{self, Action, Actor, Entry},
        prefs::{self, Preferences},
        sessions,
        users::{self, User},
    },
    error::{AppError, AppResult},
    net::Client,
    perms::{self, Permissions},
    state::AppState,
};

/// Usernames longer than this cannot exist; such attempts are rejected
/// before any work is done.
const MAX_LOGIN_NAME_LEN: usize = 256;

/// What the frontend needs to know about the current visitor. Returned by
/// `GET /me`, and by login and setup.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    principal: Kind,
    user: Option<User>,
    /// What the visitor may do right now (read-only mode applied), so the
    /// UI can hide what would be refused anyway.
    permissions: Permissions,
    read_only: bool,
    /// The user's stored preferences, which the page applies and mirrors
    /// into `localStorage`. `None` for the public visitor, whose
    /// preferences live in the browser only.
    preferences: Option<Preferences>,
}

impl Me {
    /// Describes `principal`, reading the current read-only setting and the
    /// user's preferences.
    pub async fn of(state: &AppState, principal: &Principal) -> AppResult<Self> {
        let read_only = perms::read_only(state).await?;
        let preferences = match principal.user() {
            Some(user) => {
                let id = user.id;
                Some(state.db.read(move |conn| prefs::get(conn, id)).await?)
            }
            None => None,
        };
        Ok(Self {
            principal: principal.kind(),
            user: principal.user().cloned(),
            permissions: perms::effective(principal, read_only),
            read_only,
            preferences,
        })
    }
}

/// `GET /api/v1/me`
pub async fn me(State(state): State<AppState>, principal: Principal) -> AppResult<axum::Json<Me>> {
    Ok(axum::Json(Me::of(&state, &principal).await?))
}

#[derive(Deserialize)]
pub struct LoginRequest {
    username: String,
    password: String,
}

/// `POST /api/v1/auth/login`
///
/// Every failure looks the same to the client ("wrong username or
/// password", same timing), so usernames cannot be probed. The one
/// exception is a disabled account with the *correct* password: telling
/// its owner why they cannot log in reveals nothing to anyone else.
pub async fn login(
    State(state): State<AppState>,
    client: Client,
    CurrentSession(previous): CurrentSession,
    headers: HeaderMap,
    Json(request): Json<LoginRequest>,
) -> AppResult<Response> {
    let LoginRequest { username, password } = request;
    let username = username.trim().to_owned();
    if username.is_empty() || password.is_empty() {
        return Err(AppError::BadRequest(
            "Enter a username and a password.".into(),
        ));
    }
    if username.len() > MAX_LOGIN_NAME_LEN || password.len() > password::MAX_LEN {
        return Err(wrong_credentials());
    }

    // Counted before the password is checked, so guessing cannot outrun the
    // limit by sending attempts in parallel.
    let attempt = state
        .throttle
        .try_begin(client.ip, &username)
        .map_err(|retry_after| AppError::TooManyRequests { retry_after })?;

    let found = {
        let username = username.clone();
        state
            .db
            .read(move |conn| users::find_for_login(conn, &username))
            .await?
    };
    let stored_hash = found.as_ref().map(|(_, hash)| hash.clone());
    let password_ok = password::verify(password, stored_hash).await;

    let (user, checked_hash) = match found {
        Some((user, hash)) if password_ok && !user.disabled => (user, hash),
        found => {
            let user = found.map(|(user, _)| user);
            let reason = match &user {
                Some(user) if password_ok && user.disabled => "account disabled",
                Some(_) => "wrong password",
                None => "unknown user",
            };
            let target = username.clone();
            state
                .db
                .write(move |tx| login_failed(tx, &client, &target, reason))
                .await?;
            return Err(match user {
                Some(user) if password_ok && user.disabled => {
                    AppError::Forbidden("This account is disabled.".into())
                }
                _ => wrong_credentials(),
            });
        }
    };

    let user_agent = user_agent(&headers).map(str::to_owned);
    let previous = previous.map(|current| current.token_hash);
    let user_id = user.id;
    let name = user.username;
    let logged_in = state
        .db
        .write(move |tx| -> AppResult<_> {
            let Some(logged_in) = session::create_for_login(
                tx,
                user_id,
                &checked_hash,
                &client,
                user_agent.as_deref(),
            )?
            else {
                // Not an `Err`: the log entry is to be committed.
                login_failed(tx, &client, &name, "account changed during login")?;
                return Ok(None);
            };
            // Session rotation: a session from before the login (possibly
            // planted by an attacker) never becomes an authenticated one.
            if let Some(previous) = previous {
                sessions::delete(tx, &previous)?;
            }
            users::record_login(tx, user_id, clock::now_unix())?;
            audit::record(
                tx,
                &Entry::new(
                    Actor::User {
                        id: user_id,
                        name: &name,
                    },
                    Action::LoginOk,
                )
                .ip(client.ip),
            )?;
            Ok(Some(logged_in))
        })
        .await?;
    let Some((user, issued)) = logged_in else {
        return Err(wrong_credentials());
    };
    state.throttle.succeeded(attempt);

    let secure = session::cookie_is_secure(&state.config, &client);
    let me = Me::of(&state, &Principal::from_user(user)).await?;
    Ok((
        [(header::SET_COOKIE, session::set_cookie(&issued, secure))],
        axum::Json(me),
    )
        .into_response())
}

fn login_failed(
    conn: &Connection,
    client: &Client,
    username: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    audit::record(
        conn,
        &Entry::new(Actor::Anonymous, Action::LoginFailed)
            .ip(client.ip)
            .target(username)
            .detail(serde_json::json!({ "reason": reason })),
    )
}

fn wrong_credentials() -> AppError {
    AppError::InvalidCredentials
}

/// `POST /api/v1/auth/logout`: ends the current session (if any) and clears
/// the cookie. Always succeeds, so a stale tab can always log out.
pub async fn logout(
    State(state): State<AppState>,
    client: Client,
    CurrentSession(current): CurrentSession,
) -> AppResult<Response> {
    if let Some(current) = current {
        let user = current.session.user;
        state
            .db
            .write(move |tx| -> rusqlite::Result<()> {
                sessions::delete(tx, &current.token_hash)?;
                audit::record(
                    tx,
                    &Entry::new(
                        Actor::User {
                            id: user.id,
                            name: &user.username,
                        },
                        Action::Logout,
                    )
                    .ip(client.ip),
                )
            })
            .await?;
    }
    let secure = session::cookie_is_secure(&state.config, &client);
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, session::clear_cookie(secure))],
    )
        .into_response())
}
