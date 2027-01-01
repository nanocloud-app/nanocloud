//! Startup sequence shared by `nanocloud serve` and the integration tests:
//!
//! 1. create / check the data directory (and write `config.toml` on first run),
//! 2. load the configuration,
//! 3. create the storage directories,
//! 4. open the database and bring its schema up to date,
//! 5. open the shared storage and check its top level (see [`access`]),
//! 6. render the frontend's page templates,
//! 7. issue a first-run setup token if no administrator exists yet.
//!
//! Everything here is synchronous and runs before the server accepts any
//! connection, so a problem stops startup with a clear message instead of
//! surfacing later as failing requests.

use std::{path::Path, sync::Arc};

use anyhow::Context;

use crate::{
    auth::{
        setup::{self, SetupStatus},
        throttle::LoginThrottle,
    },
    clock,
    config::{Config, Overrides},
    data_dir,
    db::{self, Db, OpenMode, migrate},
    fs::{Storage, access},
    jobs::JanitorSignal,
    state::AppState,
    stream::DownloadThrottle,
    thumbs::{Thumbnailer, ThumbnailerConfig},
    update::{check::UpdateCheck, github::Releases},
    upload::Uploads,
    web::{self, Frontend},
};

/// What startup did, for the console banner.
#[derive(Debug, Clone)]
pub struct StartupReport {
    pub storage_created: bool,
    /// Items at the top of the storage NanoCloud cannot work with (see
    /// [`access::scan`]). Only a warning: `nanocloud doctor` has details.
    pub storage_problems: u64,
    pub migration: migrate::Outcome,
    /// Set while no admin exists: the token that authorizes `/setup`.
    pub setup_token: Option<String>,
}

/// Prepares everything the server needs and returns the shared state.
pub fn bootstrap(
    data_dir: &Path,
    overrides: Overrides,
) -> anyhow::Result<(AppState, StartupReport)> {
    data_dir::init(data_dir)?;
    let config = Config::load(data_dir, overrides)?;
    let prepared = data_dir::prepare(&config)?;

    let db_path = config.db_file();
    let mut conn = db::open_writer(&db_path, OpenMode::Create)
        .with_context(|| format!("cannot open the database {}", db_path.display()))?;
    let policy = migrate::BackupPolicy {
        dir: config.backups_dir(),
        keep: config.backups_to_keep,
    };
    let migration = match migrate::run(&mut conn, &policy) {
        Ok(outcome) => outcome,
        // After going back to an older binary: say exactly how to restore
        // a backup this version can read.
        Err(err @ migrate::MigrateError::DatabaseTooNew { binary, .. }) => {
            let advice = db::backup::restore_instructions(data_dir, &policy.dir, binary);
            return Err(anyhow::anyhow!("{err}\n{advice}"));
        }
        Err(err) => return Err(anyhow::Error::new(err).context("database upgrade failed")),
    };

    let storage = Storage::open(&config.storage_dir)
        .with_context(|| {
            format!(
                "cannot open the storage folder {}",
                config.storage_dir.display()
            )
        })?
        .with_modes(config.new_items);
    let storage_problems = top_level_problems(storage.root());

    let frontend =
        Frontend::new(web::Mode::for_this_build()).context("the embedded frontend is broken")?;

    // A new token on every start: only its hash is stored, so an earlier
    // one could not be printed again anyway.
    let setup_token = setup::issue_if_pending(&conn).context("cannot issue a setup token")?;

    let uploads = Arc::new(Uploads::new(config.uploads_dir()));
    let state = AppState {
        db: Db::new(conn, &db_path),
        config: Arc::new(config),
        storage: Arc::new(storage),
        web: Arc::new(frontend),
        throttle: Arc::new(LoginThrottle::new()),
        downloads: Arc::new(DownloadThrottle::default()),
        uploads,
        thumbnails: Arc::new(Thumbnailer::new(ThumbnailerConfig::default())),
        setup: Arc::new(SetupStatus::new(setup_token.is_none())),
        updates: Arc::new(UpdateCheck::new(Releases::from_env())),
        started_at: clock::now_unix(),
        janitor: Arc::new(JanitorSignal::default()),
        lifecycle: Arc::default(),
    };
    let report = StartupReport {
        storage_created: prepared.storage_created,
        storage_problems,
        migration,
        setup_token,
    };
    Ok((state, report))
}

/// How many items at the top of the storage NanoCloud cannot work with.
/// Cheap (one folder), so it runs on every start; a failure counts as none
/// (the storage itself was checked to be writable already).
fn top_level_problems(root: &Path) -> u64 {
    let limits = access::Limits {
        max_depth: Some(0),
        max_items: 10_000,
        keep: 0,
    };
    access::scan(root, limits).map_or(0, |scan| scan.problem_count)
}
