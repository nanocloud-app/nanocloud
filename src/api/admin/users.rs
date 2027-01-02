//! `/api/v1/admin/users`: account management. The rules (no self-lockout,
//! an enabled admin always remains) live in [`crate::auth::accounts`].

use axum::{extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    api::extract::{Json, Path},
    auth::{
        accounts::{self, Acting, Changes, NewAccount},
        password,
        principal::Admin,
    },
    db::{
        settings,
        users::{self, Role, User},
    },
    error::{AppError, AppResult},
    net::Client,
    perms::Permissions,
    state::AppState,
};

/// `GET /api/v1/admin/users`: every account, admins first.
pub async fn list(State(state): State<AppState>, _: Admin) -> AppResult<axum::Json<Vec<User>>> {
    Ok(axum::Json(state.db.read(users::list).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateRequest {
    username: String,
    /// Omitted: a random password is generated and returned once.
    password: Option<String>,
    #[serde(default = "ordinary_user")]
    role: Role,
    /// Omitted: the configured default permissions for new users.
    permissions: Option<Permissions>,
}

fn ordinary_user() -> Role {
    Role::User
}

/// The answer to requests that may have generated a password.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WithPassword {
    user: User,
    /// The generated password. It is shown to the admin this one time and
    /// never stored in readable form.
    #[serde(skip_serializing_if = "Option::is_none")]
    generated_password: Option<String>,
}

/// `POST /api/v1/admin/users` → `201`
pub async fn create(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Json(request): Json<CreateRequest>,
) -> AppResult<(StatusCode, axum::Json<WithPassword>)> {
    let username = request.username.trim().to_owned();
    // Checked before the slow hashing; the service checks again.
    crate::auth::validate_username(&username).map_err(AppError::BadRequest)?;
    let (password, generated) = chosen_or_generated(request.password)?;
    let password_hash = password::hash(password).await?;
    let role = request.role;
    let permissions = request.permissions;

    let user = state
        .db
        .write(move |tx| {
            let admin = admin.recheck(tx)?;
            let permissions = match permissions {
                Some(chosen) => chosen,
                None => settings::DEFAULT_USER_PERMISSIONS.get(tx)?,
            };
            accounts::create(
                tx,
                Acting {
                    admin: &admin,
                    ip: client.ip,
                },
                &NewAccount {
                    username: &username,
                    password_hash: &password_hash,
                    role,
                    permissions,
                },
            )
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        axum::Json(WithPassword {
            user,
            generated_password: generated,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateRequest {
    username: Option<String>,
    role: Option<Role>,
    disabled: Option<bool>,
    permissions: Option<Permissions>,
}

/// `PATCH /api/v1/admin/users/{id}`: changes the attributes present.
pub async fn update(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Path(id): Path<i64>,
    Json(request): Json<UpdateRequest>,
) -> AppResult<axum::Json<User>> {
    let changes = Changes {
        username: request.username.map(|name| name.trim().to_owned()),
        role: request.role,
        disabled: request.disabled,
        permissions: request.permissions,
    };
    let user = state
        .db
        .write(move |tx| {
            let admin = admin.recheck(tx)?;
            accounts::update(
                tx,
                Acting {
                    admin: &admin,
                    ip: client.ip,
                },
                id,
                &changes,
            )
        })
        .await?;
    Ok(axum::Json(user))
}

/// `DELETE /api/v1/admin/users/{id}` → `204`
pub async fn delete(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    state
        .db
        .write(move |tx| {
            let admin = admin.recheck(tx)?;
            accounts::delete(
                tx,
                Acting {
                    admin: &admin,
                    ip: client.ip,
                },
                id,
            )
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ResetRequest {
    /// Omitted: a random password is generated and returned once.
    password: Option<String>,
}

/// `POST /api/v1/admin/users/{id}/password`: sets a new password and signs
/// the user out everywhere.
pub async fn reset_password(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Path(id): Path<i64>,
    Json(request): Json<ResetRequest>,
) -> AppResult<axum::Json<WithPassword>> {
    let (password, generated) = chosen_or_generated(request.password)?;
    let password_hash = password::hash(password).await?;
    let user = state
        .db
        .write(move |tx| {
            let current = admin.0.token_hash;
            let admin = admin.recheck(tx)?;
            accounts::reset_password(
                tx,
                Acting {
                    admin: &admin,
                    ip: client.ip,
                },
                id,
                &password_hash,
                &current,
            )
        })
        .await?;
    Ok(axum::Json(WithPassword {
        user,
        generated_password: generated,
    }))
}

/// `DELETE /api/v1/admin/users/{id}/sessions`: signs the user out
/// everywhere.
pub async fn revoke_sessions(
    State(state): State<AppState>,
    client: Client,
    admin: Admin,
    Path(id): Path<i64>,
) -> AppResult<axum::Json<serde_json::Value>> {
    let revoked = state
        .db
        .write(move |tx| {
            let current = admin.0.token_hash;
            let admin = admin.recheck(tx)?;
            accounts::revoke_sessions(
                tx,
                Acting {
                    admin: &admin,
                    ip: client.ip,
                },
                id,
                &current,
            )
        })
        .await?;
    Ok(axum::Json(json!({ "revoked": revoked })))
}

/// The admin's chosen password (validated), or a generated one, which is
/// then also returned so it can be shown.
fn chosen_or_generated(chosen: Option<String>) -> AppResult<(String, Option<String>)> {
    match chosen {
        Some(password) => {
            password::validate_new(&password).map_err(AppError::BadRequest)?;
            Ok((password, None))
        }
        None => {
            let password = password::generate();
            Ok((password.clone(), Some(password)))
        }
    }
}
