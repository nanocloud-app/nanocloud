//! The signed-in user's own account: preferences, password and sessions
//! ("signed in on these devices").
//!
//! * `GET  /api/v1/me/preferences`, `PUT /api/v1/me/preferences`
//! * `POST /api/v1/me/password`
//! * `GET  /api/v1/me/sessions`, `DELETE /api/v1/me/sessions` (all others),
//!   `DELETE /api/v1/me/sessions/{id}`
//!
//! All of them need an account: the public visitor gets `401`. Changes are
//! made with the account as it is when they are written, not as it was when
//! the request began (see [`SignedIn::recheck`]).

use axum::{
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::extract::{Json, Path};
use crate::{
    auth::{password, principal::SignedIn, session},
    clock,
    db::{
        audit::{self, Action, Actor, Entry},
        prefs::{self, Preferences},
        sessions::{self, SessionInfo, Whose},
        users::{self, Role, User},
    },
    error::{AppError, AppResult},
    hash,
    net::Client,
    state::AppState,
};

// ------------------------------------------------------------ preferences

/// `GET /api/v1/me/preferences`
pub async fn preferences(
    State(state): State<AppState>,
    SignedIn { user, .. }: SignedIn,
) -> AppResult<axum::Json<Preferences>> {
    let prefs = state.db.read(move |conn| prefs::get(conn, user.id)).await?;
    Ok(axum::Json(prefs))
}

/// `PUT /api/v1/me/preferences`: changes the preferences present in the
/// body, keeps the others, and returns the result.
pub async fn update_preferences(
    State(state): State<AppState>,
    signed_in: SignedIn,
    Json(mut changes): Json<Preferences>,
) -> AppResult<axum::Json<Preferences>> {
    let prefs = state
        .db
        .write(move |tx| -> AppResult<Preferences> {
            let user = signed_in.recheck(tx)?;
            // Hidden items are an admin feature; for anyone else the flag
            // would be a no-op, so it is not stored.
            if user.role != Role::Admin {
                changes.show_hidden = None;
            }
            let merged = prefs::get(tx, user.id)?.merged(changes);
            prefs::set(tx, user.id, &merged)?;
            Ok(merged)
        })
        .await?;
    Ok(axum::Json(prefs))
}

// --------------------------------------------------------------- password

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

/// `POST /api/v1/me/password`: changes the user's own password.
///
/// Needs the current password (a session alone is not enough, so a
/// borrowed or stolen session cannot lock the owner out). Wrong guesses
/// count towards the login throttle. Every other session of the user ends;
/// this one stays.
pub async fn change_password(
    State(state): State<AppState>,
    client: Client,
    signed_in: SignedIn,
    Json(request): Json<PasswordChange>,
) -> AppResult<StatusCode> {
    password::validate_new(&request.new).map_err(AppError::BadRequest)?;
    // Before the current password is looked at: a session that has ended
    // must not go on trying passwords with requests it started earlier.
    let user = {
        let signed_in = signed_in.clone();
        state.db.read(move |conn| signed_in.recheck(conn)).await?
    };
    confirm_password(&state, &client, &user, request.current).await?;

    let new_hash = password::hash(request.new).await?;
    state
        .db
        .write(move |tx| -> AppResult<()> {
            let user = signed_in.recheck(tx)?;
            users::set_password(tx, user.id, &new_hash)?;
            let revoked = sessions::delete_others(tx, user.id, &signed_in.token_hash)?;
            audit::record(
                tx,
                &Entry::new(Actor::of(&user), Action::PasswordChanged)
                    .ip(client.ip)
                    .detail(json!({ "sessionsRevoked": revoked })),
            )?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Asks a signed-in user for their password again, before a change that
/// should take more than a session. Wrong guesses count towards the login
/// throttle.
pub(super) async fn confirm_password(
    state: &AppState,
    client: &Client,
    user: &User,
    password: String,
) -> AppResult<()> {
    if password.len() > password::MAX_LEN {
        return Err(wrong_current_password());
    }
    let attempt = state
        .throttle
        .try_begin(client.ip, &user.username)
        .map_err(|retry_after| {
            tracing::debug!("password confirmation for {} throttled", user.username);
            AppError::TooManyRequests { retry_after }
        })?;
    let stored = {
        let name = user.username.clone();
        state
            .db
            .read(move |conn| users::find_for_login(conn, &name))
            .await?
            .map(|(_, hash)| hash)
    };
    if !password::verify(password, stored).await {
        tracing::debug!("password confirmation for {} failed", user.username);
        return Err(wrong_current_password());
    }
    state.throttle.succeeded(attempt);
    Ok(())
}

/// `403`, not `401`: the user *is* signed in, and a `401` would make the
/// page think the session had ended.
fn wrong_current_password() -> AppError {
    AppError::Forbidden("The current password is wrong.".into())
}

// --------------------------------------------------------------- sessions

/// A session in a list, flagged if it is the one making the request.
#[derive(Serialize)]
pub struct ListedSession {
    #[serde(flatten)]
    pub info: SessionInfo,
    pub current: bool,
}

/// Lists active sessions, marking the request's own.
pub(super) async fn list_sessions(
    state: &AppState,
    whose: Whose,
    current: &[u8; 32],
) -> AppResult<Vec<ListedSession>> {
    let now = clock::now_unix();
    let idle_cutoff = now - session::IDLE_TIMEOUT.as_secs() as i64;
    let list = state
        .db
        .read(move |conn| sessions::list_active(conn, whose, now, idle_cutoff))
        .await?;
    let current = hash::to_hex(current);
    Ok(list
        .into_iter()
        .map(|info| ListedSession {
            current: info.id == current,
            info,
        })
        .collect())
}

/// Parses a session ID from a URL (the hex token hash).
pub(super) fn session_id(text: &str) -> AppResult<[u8; 32]> {
    hash::from_hex(text).ok_or_else(|| AppError::NotFound("No such session.".into()))
}

/// `GET /api/v1/me/sessions`
pub async fn sessions(
    State(state): State<AppState>,
    SignedIn { user, token_hash }: SignedIn,
) -> AppResult<axum::Json<Vec<ListedSession>>> {
    Ok(axum::Json(
        list_sessions(&state, Whose::User(user.id), &token_hash).await?,
    ))
}

/// `DELETE /api/v1/me/sessions/{id}`: signs one of the user's devices out.
/// Ending the request's own session is a logout, so the cookie is cleared.
pub async fn revoke_session(
    State(state): State<AppState>,
    client: Client,
    signed_in: SignedIn,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let target = session_id(&id)?;
    let own = signed_in.token_hash;
    let deleted = state
        .db
        .write(move |tx| -> AppResult<bool> {
            let user = signed_in.recheck(tx)?;
            let deleted = sessions::delete_own(tx, &target, user.id)?;
            if deleted {
                audit::record(
                    tx,
                    &Entry::new(Actor::of(&user), Action::SessionsRevoked)
                        .ip(client.ip)
                        .detail(json!({ "count": 1 })),
                )?;
            }
            Ok(deleted)
        })
        .await?;
    if !deleted {
        return Err(AppError::NotFound("No such session.".into()));
    }
    if target == own {
        let secure = session::cookie_is_secure(&state.config, &client);
        return Ok((
            StatusCode::NO_CONTENT,
            [(header::SET_COOKIE, session::clear_cookie(secure))],
        )
            .into_response());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /api/v1/me/sessions`: signs out every other device.
pub async fn revoke_other_sessions(
    State(state): State<AppState>,
    client: Client,
    signed_in: SignedIn,
) -> AppResult<axum::Json<serde_json::Value>> {
    let revoked = state
        .db
        .write(move |tx| -> AppResult<usize> {
            let user = signed_in.recheck(tx)?;
            let revoked = sessions::delete_others(tx, user.id, &signed_in.token_hash)?;
            audit::record(
                tx,
                &Entry::new(Actor::of(&user), Action::SessionsRevoked)
                    .ip(client.ip)
                    .detail(json!({ "count": revoked })),
            )?;
            Ok(revoked)
        })
        .await?;
    Ok(axum::Json(json!({ "revoked": revoked })))
}
