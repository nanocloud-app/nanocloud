//! `/api/v1/admin/sessions`: every user's active sessions.

use axum::{extract::State, http::StatusCode};
use serde_json::json;

use crate::{
    api::{
        extract::Path,
        me::{ListedSession, list_sessions, session_id},
    },
    auth::principal::{Admin, SignedIn},
    db::{
        audit::{self, Action, Actor, Entry},
        sessions::{self, Whose},
        users,
    },
    error::{AppError, AppResult},
    net::Client,
    state::AppState,
};

/// `GET /api/v1/admin/sessions`: all active sessions, most recently used
/// first. The admin's own is flagged `current`.
pub async fn list(
    State(state): State<AppState>,
    signed_in: SignedIn,
    _: Admin,
) -> AppResult<axum::Json<Vec<ListedSession>>> {
    Ok(axum::Json(
        list_sessions(&state, Whose::Everyone, &signed_in.token_hash).await?,
    ))
}

/// `DELETE /api/v1/admin/sessions/{id}`: signs that device out.
pub async fn revoke(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    let target = session_id(&id)?;
    state
        .db
        .write(move |tx| -> AppResult<()> {
            let admin = admin.recheck(tx)?;
            let owner = sessions::revoke(tx, &target)?
                .ok_or_else(|| AppError::NotFound("No such session.".into()))?;
            let name = users::find(tx, owner)?.map(|user| user.username);
            let mut entry = Entry::new(Actor::of(&admin), Action::SessionsRevoked)
                .ip(client.ip)
                .detail(json!({ "count": 1 }));
            entry.target = name.as_deref();
            audit::record(tx, &entry)?;
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
