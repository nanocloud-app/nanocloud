//! `POST /api/v1/setup`: creates the first administrator (first-run setup).

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

use super::{
    auth::Me,
    extract::{Json, user_agent},
};
use crate::{
    auth::{self, Principal, password, session, setup},
    clock,
    db::{
        audit::{self, Action, Actor, Entry},
        users::{self, NewUser, Role, UserError},
    },
    error::{AppError, AppResult},
    net::Client,
    perms::Permissions,
    state::AppState,
};

#[derive(Deserialize)]
pub struct SetupRequest {
    token: String,
    username: String,
    password: String,
}

/// Creates the first admin and logs them in.
///
/// * `409` once an admin exists (setup can never run twice);
/// * `403` without the current setup token;
/// * `400` for an invalid username or password.
pub async fn setup(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Json(request): Json<SetupRequest>,
) -> AppResult<Response> {
    if state.setup.is_done(&state.db).await? {
        return Err(already_done());
    }
    let username = request.username.trim().to_owned();
    auth::validate_username(&username).map_err(AppError::BadRequest)?;
    password::validate_new(&request.password).map_err(AppError::BadRequest)?;

    // Check the token before the (deliberately slow) password hashing, so
    // requests without it cost almost nothing.
    let token = request.token.trim().to_owned();
    if !state
        .db
        .read({
            let token = token.clone();
            move |conn| setup::token_matches(conn, &token)
        })
        .await?
    {
        return Err(invalid_token());
    }
    let password_hash = password::hash(request.password).await?;

    let user_agent = user_agent(&headers).map(str::to_owned);
    let (user, issued) = state
        .db
        .write(move |tx| -> AppResult<_> {
            // Re-checked inside the transaction: two concurrent requests with
            // the same token cannot both succeed.
            if users::admin_exists(tx)? {
                return Err(already_done());
            }
            if !setup::token_matches(tx, &token)? {
                return Err(invalid_token());
            }
            let id = users::create(
                tx,
                &NewUser {
                    username: &username,
                    password_hash: &password_hash,
                    role: Role::Admin,
                    permissions: Permissions::ALL,
                },
            )
            .map_err(|err| match err {
                UserError::UsernameTaken => {
                    AppError::Conflict("That username is already taken.".into())
                }
                UserError::Sqlite(err) => err.into(),
            })?;
            setup::consume(tx)?;

            let issued = session::create(tx, id, &client, user_agent.as_deref())?;
            users::record_login(tx, id, clock::now_unix())?;
            audit::record(
                tx,
                &Entry::new(
                    Actor::User {
                        id,
                        name: &username,
                    },
                    Action::Setup,
                )
                .ip(client.ip)
                .target(&username),
            )?;
            let user = users::find_by_name(tx, &username)?
                .ok_or_else(|| anyhow::anyhow!("the new admin account vanished"))?;
            Ok((user, issued))
        })
        .await?;
    state.setup.mark_done();
    tracing::info!("setup complete: administrator '{}' created", user.username);

    let secure = session::cookie_is_secure(&state.config, &client);
    let me = Me::of(&state, &Principal::from_user(user)).await?;
    Ok((
        StatusCode::CREATED,
        [(header::SET_COOKIE, session::set_cookie(&issued, secure))],
        axum::Json(me),
    )
        .into_response())
}

fn already_done() -> AppError {
    AppError::Conflict("Setup is already complete. Log in instead.".into())
}

fn invalid_token() -> AppError {
    AppError::Forbidden(
        "The setup token is missing or invalid. Use the link printed on the server's console, \
         or run `nanocloud admin setup-token` on the server to get a new one."
            .into(),
    )
}
