//! The chunked, resumable upload engine. Chunks are written in place into
//! a single pre-allocated file, and finished uploads are moved into storage
//! with an atomic, no-overwrite rename.
//!
//! Implemented in milestone M6 (see plan.md).
