//! Who is making a request: an admin, a regular user, or the public
//! (anonymous) visitor.
//!
//! Handlers take a [`Principal`] argument to require *some* identity: with
//! no valid session the request is answered with `401`, unless public access
//! is enabled, in which case it proceeds as [`Principal::Public`].
//!
//! An extractor answers for the moment the request's headers arrived. The
//! body may follow much later, and meanwhile the account may have been
//! demoted, disabled, signed out or deleted. So whatever changes something
//! asks again: [`SignedIn::recheck`] and [`Admin::recheck`] inside the write
//! transaction that makes the change, and [`Caller::current`] for file
//! operations, once the body is in.

use axum::{extract::FromRequestParts, http::request::Parts};
use rusqlite::Connection;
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
        let public = state.db.read(public_permissions).await?;
        public.map(Self::Public).ok_or(AppError::Unauthorized)
    }
}

/// The public visitor's permissions, or `None` while public access is off.
fn public_permissions(conn: &Connection) -> rusqlite::Result<Option<Permissions>> {
    settings::PUBLIC_ENABLED
        .get(conn)?
        .then(|| settings::PUBLIC_PERMISSIONS.get(conn))
        .transpose()
}

/// The account behind a session that is still valid: `401` otherwise.
fn current_user(conn: &Connection, token_hash: &[u8; 32]) -> Result<User, AppError> {
    match session::find_valid(conn, token_hash)? {
        Some(session) => Ok(session.user),
        None => {
            tracing::debug!("refused: the session ended while the request was in progress");
            Err(AppError::Unauthorized)
        }
    }
}

/// Who asks for a file operation, kept so it can be established again when
/// the request's body has arrived. Refuses what [`Principal`] refuses.
#[derive(Debug, Clone, Copy)]
pub struct Caller {
    /// `None` for the public visitor.
    session: Option<[u8; 32]>,
}

impl Caller {
    /// The principal as of now. A request that came with a session is
    /// refused when that session ends; it does not become the public's.
    pub fn current(self, conn: &Connection) -> Result<Principal, AppError> {
        match self.session {
            Some(token_hash) => current_user(conn, &token_hash).map(Principal::from_user),
            None => public_permissions(conn)?
                .map(Principal::Public)
                .ok_or(AppError::Unauthorized),
        }
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        Principal::from_request_parts(parts, state).await?;
        let current = CurrentSession::from_request_parts(parts, state).await?.0;
        Ok(Self {
            session: current.map(|current| current.token_hash),
        })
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

impl SignedIn {
    /// The account as it is now, if the request's session is still valid:
    /// `401` otherwise.
    pub fn recheck(&self, conn: &Connection) -> Result<User, AppError> {
        current_user(conn, &self.token_hash)
    }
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
pub struct Admin(pub SignedIn);

impl Admin {
    /// [`SignedIn::recheck`], and the account must still be an admin.
    pub fn recheck(&self, conn: &Connection) -> Result<User, AppError> {
        let user = self.0.recheck(conn)?;
        require_admin(&user)?;
        Ok(user)
    }
}

fn require_admin(user: &User) -> Result<(), AppError> {
    match user.role {
        Role::Admin => Ok(()),
        Role::User => Err(AppError::Forbidden(
            "Only administrators can do this.".into(),
        )),
    }
}

impl FromRequestParts<AppState> for Admin {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let signed_in = SignedIn::from_request_parts(parts, state).await?;
        require_admin(&signed_in.user)?;
        Ok(Self(signed_in))
    }
}
