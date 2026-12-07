-- 0002_uploads — resumable upload sessions (milestone M6).
--
-- IMMUTABLE once released (see 0001_init.sql).
--
-- One row per upload in progress. The data itself is written straight into
-- <storage>/.nanocloud/uploads/<id>.part; this table only records what has
-- arrived, so an upload survives browser reloads and server restarts, and
-- can be continued from another device.

CREATE TABLE uploads (
    -- 128 random bits (hex). Doubles as the temp file name, and for public
    -- visitors as the only proof that the upload is theirs.
    id              TEXT    PRIMARY KEY CHECK (length(id) = 32),
    -- NULL: started by a public (anonymous) visitor.
    owner_user_id   INTEGER REFERENCES users (id) ON DELETE CASCADE,

    -- Destination: folder (storage-relative, '' = root) and file name.
    dir             TEXT    NOT NULL,
    name            TEXT    NOT NULL,
    -- Create missing folders of `dir` on completion (folder uploads).
    create_folders  INTEGER NOT NULL DEFAULT 0 CHECK (create_folders IN (0, 1)),

    size            INTEGER NOT NULL CHECK (size >= 0),
    mtime           INTEGER,                           -- applied on completion
    -- Opaque, chosen by the client (name, size, modification time, ...):
    -- the same file offered again resumes this upload.
    fingerprint     TEXT    NOT NULL,

    chunk_size      INTEGER NOT NULL CHECK (chunk_size > 0),
    total_chunks    INTEGER NOT NULL CHECK (total_chunks >= 0),
    -- One bit per chunk, set once the chunk is safely on disk.
    received        BLOB    NOT NULL,

    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL                   -- drives expiry
) STRICT;

-- Resuming: "is this file already being uploaded there by this account?"
CREATE INDEX uploads_resume ON uploads (owner_user_id, dir, name, fingerprint);
-- The janitor's stale-upload sweep.
CREATE INDEX uploads_updated ON uploads (updated_at);
