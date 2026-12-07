//! SQLite access: one writer connection plus a small reader pool, the
//! schema migrator, and one repository module per table. This is the only
//! place in the code base that contains SQL.
//!
//! Implemented in milestone M1 (see plan.md).
