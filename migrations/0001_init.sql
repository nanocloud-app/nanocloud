-- 0001_init — initial NanoCloud v4 schema.
--
-- IMMUTABLE once released: never edit this file after a release; add a new
-- migration instead (the migrator verifies checksums of applied migrations).
--
-- Conventions
--   * Timestamps are unix seconds (UTC), stored as INTEGER.
--   * Booleans are INTEGER 0/1, enforced with CHECK constraints.
--   * JSON is stored as TEXT and validated with json_valid().
--   * STRICT tables: SQLite rejects values of the wrong type.
--
-- The directory tree is deliberately NOT stored here: the filesystem is the
-- single source of truth for files and folders.

-- Accounts. The public (anonymous) user is not a row; its permissions are
-- a setting. Admins implicitly have every permission.
CREATE TABLE users (
    id                  INTEGER PRIMARY KEY,
    username            TEXT    NOT NULL COLLATE NOCASE UNIQUE,
    password_hash       TEXT    NOT NULL,              -- Argon2id PHC string
    role                TEXT    NOT NULL CHECK (role IN ('admin', 'user')),
    disabled            INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1)),

    -- Write permissions on the shared storage. Viewing is always allowed.
    perm_upload         INTEGER NOT NULL DEFAULT 0 CHECK (perm_upload IN (0, 1)), -- incl. new folders
    perm_rename         INTEGER NOT NULL DEFAULT 0 CHECK (perm_rename IN (0, 1)),
    perm_move           INTEGER NOT NULL DEFAULT 0 CHECK (perm_move   IN (0, 1)),
    perm_delete         INTEGER NOT NULL DEFAULT 0 CHECK (perm_delete IN (0, 1)),

    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    password_changed_at INTEGER NOT NULL,
    last_login_at       INTEGER
) STRICT;

-- Login sessions. Only sha256(cookie token) is stored, so a leaked database
-- cannot be used to hijack sessions.
CREATE TABLE sessions (
    token_hash   BLOB    PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at   INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,                     -- drives the idle timeout
    expires_at   INTEGER NOT NULL,                     -- absolute limit
    ip           TEXT,
    user_agent   TEXT
) STRICT, WITHOUT ROWID;

CREATE INDEX sessions_by_user ON sessions (user_id);
CREATE INDEX sessions_by_expiry ON sessions (expires_at);   -- janitor cleanup

-- Per-user UI preferences (theme, view, sort, show_hidden, ...), as one
-- JSON object so new preferences need no schema change.
CREATE TABLE user_prefs (
    user_id    INTEGER PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    prefs      TEXT    NOT NULL CHECK (json_valid(prefs)),
    updated_at INTEGER NOT NULL
) STRICT;

-- Runtime settings changed from the admin console (public access, read-only
-- mode, ...). Keys and defaults are defined in src/db/settings.rs.
CREATE TABLE settings (
    key        TEXT    PRIMARY KEY,
    value      TEXT    NOT NULL CHECK (json_valid(value)),
    updated_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Security-relevant events (logins, setup, user and settings changes).
CREATE TABLE audit_log (
    id            INTEGER PRIMARY KEY,
    ts            INTEGER NOT NULL,
    actor_user_id INTEGER REFERENCES users (id) ON DELETE SET NULL,
    actor_name    TEXT,             -- username at the time; NULL = public or system
    ip            TEXT,
    action        TEXT    NOT NULL, -- e.g. 'login.ok', 'user.create'
    target        TEXT,
    detail        TEXT    CHECK (detail IS NULL OR json_valid(detail))
) STRICT;

CREATE INDEX audit_log_by_time ON audit_log (ts);
