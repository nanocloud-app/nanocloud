//! Who is making a request: an admin, a regular user, or the public
//! (anonymous) visitor.
//!
//! Handlers take a [`Principal`] argument to require *some* identity: with
//! no valid session the request is answered with `401`, unless public access
//! is enabled, in which case it proceeds as [`Principal::Public`].

use axum::{extract::FromRequestParts, http::request::Parts};
use serde::Serialize;

use super::session::{self, Current};
use crate::{
    db::{
        settings,
        users::{Role, User},
    },
    error::AppError,
    perms::Permissions,
    state::AppState,
};

/// The identity a request acts as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    Admin(User),
    User(User),
    /// A visitor without a session, while public access is enabled. Carries
    /// the permissions the admin granted to the public.
    Public(Permissions),
}

/// The principal kind as sent to the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Admin,
    User,
    Public,
}

impl Principal {
    /// The principal of a logged-in user.
    pub fn from_user(user: User) -> Self {
        match user.role {
            Role::Admin => Self::Admin(user),
            Role::User => Self::User(user),
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Admin(_) => Kind::Admin,
            Self::User(_) => Kind::User,
            Self::Public(_) => Kind::Public,
        }
    }

    /// The account, unless this is the public visitor.
    pub fn user(&self) -> Option<&User> {
        match self {
            Self::Admin(user) | Self::User(user) => Some(user),
            Self::Public(_) => None,
        }
    }

    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin(_))
    }

    /// What this principal may do (before the global read-only switch).
    pub fn permissions(&self) -> Permissions {
        match self {
            Self::Admin(user) | Self::User(user) => user.effective_permissions(),
            Self::Public(permissions) => *permissions,
        }
    }
}

impl FromRequestParts<AppState> for Principal {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        if let Some(current) = CurrentSession::from_request_parts(parts, state).await?.0 {
            return Ok(Self::from_user(current.session.user));
        }
        let public = state
            .db
            .read(|conn| {
                // The public permissions, or `None` if public access is off.
                settings::PUBLIC_ENABLED
                    .get(conn)?
                    .then(|| settings::PUBLIC_PERMISSIONS.get(conn))
                    .transpose()
            })
            .await?;
        public.map(Self::Public).ok_or(AppError::Unauthorized)
    }
}

/// The request's valid session, if any. Never rejects.
///
/// The lookup result is cached in the request, so several extractors in one
/// handler (or a middleware and a handler) cost one database query.
#[derive(Debug, Clone)]
pub struct CurrentSession(pub Option<Current>);

impl FromRequestParts<AppState> for CurrentSession {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        if let Some(cached) = parts.extensions.get::<CurrentSession>() {
            return Ok(cached.clone());
        }
        let current = Self(session::authenticate(&state.db, &parts.headers).await?);
        parts.extensions.insert(current.clone());
        Ok(current)
    }
}

/// A logged-in user (admin or not) and their session. Handlers that only
/// make sense for an account (preferences, own password, own sessions)
/// take this: the public visitor gets `401`.
#[derive(Debug, Clone)]
pub struct SignedIn {
    pub user: User,
    /// Identifies the request's own session (e.g. to keep it when the
    /// user signs out everywhere else).
    pub token_hash: [u8; 32],
}

impl FromRequestParts<AppState> for SignedIn {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let current = CurrentSession::from_request_parts(parts, state)
            .await?
            .0
            .ok_or(AppError::Unauthorized)?;
        Ok(Self {
            user: current.session.user,
            token_hash: current.token_hash,
        })
    }
}

/// A logged-in admin. Every admin-console handler takes this, so no admin
/// route can be reached without it: `401` without a session, `403` for
/// other users.
#[derive(Debug, Clone)]
pub struct Admin(pub User);

impl FromRequestParts<AppState> for Admin {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let SignedIn { user, .. } = SignedIn::from_request_parts(parts, state).await?;
        match user.role {
            Role::Admin => Ok(Self(user)),
            Role::User => Err(AppError::Forbidden(
                "Only administrators can do this.".into(),
            )),
        }
    }
}
