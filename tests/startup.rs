//! First start, restart and upgrade behaviour of the data directory and
//! database, through the same `bootstrap` code path `nanocloud serve` uses.

mod common;

use common::TestApp;
use nanocloud::{
    bootstrap,
    config::Overrides,
    db::{self, OpenMode, migrate},
};

#[tokio::test]
async fn first_start_creates_layout_and_schema() {
    let app = TestApp::new();
    let data = app.data_dir();

    assert!(data.join("config.toml").is_file());
    assert!(data.join("nanocloud.db").is_file());
    assert!(data.join("backups").is_dir());
    assert!(data.join("storage/.nanocloud/uploads").is_dir());

    let version: u32 = app.state.db.read(migrate::current_version).await.unwrap();
    assert_eq!(version, migrate::latest_version());
}

#[test]
fn restarting_changes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");

    let (_, first) = bootstrap::bootstrap(&data, Overrides::default()).unwrap();
    assert_eq!(first.migration.from, 0);
    assert!(first.storage_created);

    let (_, second) = bootstrap::bootstrap(&data, Overrides::default()).unwrap();
    assert_eq!(second.migration.from, second.migration.to);
    assert_eq!(second.migration.backup, None);
    assert!(!second.storage_created);

    // Nothing to upgrade, so no backup was taken.
    assert_eq!(std::fs::read_dir(data.join("backups")).unwrap().count(), 0);
}

#[test]
fn startup_refuses_a_database_from_a_newer_version() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    drop(bootstrap::bootstrap(&data, Overrides::default()).unwrap());

    // Pretend a future NanoCloud upgraded the schema.
    let future = migrate::latest_version() + 1;
    let conn = db::open_writer(&data.join("nanocloud.db"), OpenMode::Existing).unwrap();
    conn.pragma_update(None, "user_version", future).unwrap();
    drop(conn);

    let err = bootstrap::bootstrap(&data, Overrides::default())
        .err()
        .expect("startup must fail");
    let message = format!("{err:#}");
    assert!(message.contains("newer NanoCloud"), "{message}");
    // No backup exists yet, so none is recommended.
    assert!(message.contains("No backup"), "{message}");
}

#[test]
fn invalid_config_stops_startup() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "prot = 1\n").unwrap();

    let err = bootstrap::bootstrap(&data, Overrides::default())
        .err()
        .expect("startup must fail");
    let message = format!("{err:#}");
    assert!(message.contains("config.toml"), "{message}");
    assert!(message.contains("prot"), "{message}");
}

#[test]
fn startup_uses_the_storage_dir_override() {
    let tmp = tempfile::tempdir().unwrap();
    let overrides = Overrides {
        storage_dir: Some(tmp.path().join("elsewhere")),
        ..Overrides::default()
    };
    let (state, report) = bootstrap::bootstrap(&tmp.path().join("data"), overrides).unwrap();

    assert!(report.storage_created);
    assert_eq!(state.config.storage_dir, tmp.path().join("elsewhere"));
    assert!(tmp.path().join("elsewhere/.nanocloud/uploads").is_dir());
    assert!(!tmp.path().join("data/storage").exists());
}
