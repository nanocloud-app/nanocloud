//! The update check behind the Info dialog (`GET /api/v1/info/update`) and
//! the `nanocloud update` command, both against a local stand-in for the
//! GitHub release API ([`ReleaseServer`]).

mod common;

use axum::http::StatusCode;
use common::{TestApp, release_server::ReleaseServer};
use nanocloud::{db::users::Role, perms::Permissions};
use serde_json::json;

/// A version newer than any real one.
const NEWER: &str = "99.0.0";

fn platform() -> String {
    nanocloud::version::platform()
}

async fn admin_app(server: &ReleaseServer) -> TestApp {
    TestApp::new()
        .with_releases(&server.api_url())
        .with_admin()
        .await
}

// ------------------------------------------------------------ Info dialog

#[tokio::test]
async fn newer_release_is_reported_by_the_api_and_cached() {
    let server = ReleaseServer::start();
    server.publish(NEWER, &platform(), b"archive".to_vec(), None);
    let app = admin_app(&server).await;

    let response = app.get("/api/v1/info/update").await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let info = response.json();
    assert_eq!(info["status"], "available");
    assert_eq!(info["currentVersion"], nanocloud::version::VERSION);
    assert_eq!(info["installType"], "binary");
    assert_eq!(info["latest"]["version"], NEWER);
    assert_eq!(info["latest"]["newer"], true);
    assert_eq!(info["latest"]["publishedAt"], "2027-01-15T10:00:00Z");
    assert!(
        info["latest"]["notes"]
            .as_str()
            .unwrap()
            .contains("Everything in 99.0.0")
    );
    assert!(info["checkedAt"].is_i64());

    // Asked again: answered from the cache, GitHub is not contacted.
    let hits = server.api_hits();
    assert_eq!(hits, 1);
    let again = app.get("/api/v1/info/update").await.json();
    assert_eq!(again["checkedAt"], info["checkedAt"]);
    assert_eq!(server.api_hits(), hits);
}

#[tokio::test]
async fn same_or_older_release_means_up_to_date() {
    let server = ReleaseServer::start();
    server.publish("3.9.0", &platform(), b"archive".to_vec(), None);
    server.publish(
        nanocloud::version::VERSION,
        &platform(),
        b"archive".to_vec(),
        None,
    );
    let app = admin_app(&server).await;

    let info = app.get("/api/v1/info/update").await.json();
    assert_eq!(info["status"], "upToDate");
    assert_eq!(info["latest"]["version"], nanocloud::version::VERSION);
    assert_eq!(info["latest"]["newer"], false);
}

#[tokio::test]
async fn no_published_releases_means_up_to_date() {
    let server = ReleaseServer::start();
    let app = admin_app(&server).await;

    let info = app.get("/api/v1/info/update").await.json();
    assert_eq!(info["status"], "upToDate");
    assert!(info["latest"].is_null());
}

#[tokio::test]
async fn failed_update_check_reports_the_reason() {
    let server = ReleaseServer::start();
    // Stable builds ask for `/releases/latest`, pre-release builds for the
    // list; fail both so the test does not depend on the crate's version.
    for path in [
        "/repos/test/nanocloud/releases",
        "/repos/test/nanocloud/releases/latest",
    ] {
        server.serve(path, 500, br#"{"message":"Server Error"}"#.to_vec());
    }
    let app = admin_app(&server).await;

    let info = app.get("/api/v1/info/update").await.json();
    assert_eq!(info["status"], "failed");
    let error = info["error"].as_str().unwrap();
    assert!(
        error.contains("500") && error.contains("Server Error"),
        "{error}"
    );
}

#[tokio::test]
async fn disabled_update_check_never_contacts_github() {
    let server = ReleaseServer::start();
    server.publish(NEWER, &platform(), b"archive".to_vec(), None);
    let app = admin_app(&server).await;
    let off = app
        .call(
            "PATCH",
            "/api/v1/admin/settings",
            Some(json!({ "updateCheck": false })),
            None,
        )
        .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.text());

    let info = app.get("/api/v1/info/update").await.json();
    assert_eq!(info["status"], "disabled");
    assert!(info["latest"].is_null() && info["checkedAt"].is_null());
    assert_eq!(server.api_hits(), 0);
}

#[tokio::test]
async fn only_admins_see_the_update_status() {
    let server = ReleaseServer::start();
    let app = admin_app(&server).await;
    let user = app.user_session("bob", Role::User, Permissions::ALL).await;

    let as_user = app
        .call("GET", "/api/v1/info/update", None, Some(&user))
        .await;
    assert_eq!(as_user.status, StatusCode::FORBIDDEN);
    let anonymous = app.call("GET", "/api/v1/info/update", None, Some("")).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(server.api_hits(), 0);
}

// ------------------------------------------------------------ nanocloud update

/// The command runs a copy of the real binary from a temporary directory,
/// so the update replaces that copy. The "new version" is a shell script
/// that reports its version like the real binary does.
#[cfg(unix)]
mod cli {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        process::{Command, Output, Stdio},
    };

    use nanocloud::{bootstrap, config::Overrides, update::github::RELEASES_URL_ENV, version};

    use super::{NEWER, platform};
    use crate::common::release_server::{ReleaseServer, tar_gz};

    /// Runs the command `build` makes and collects its output.
    ///
    /// Tests run in parallel threads. While one copies its binary, a process
    /// another thread forks can briefly inherit the open write handle, and
    /// executing the file then fails with ETXTBSY ("Text file busy", errno
    /// 26). It clears as soon as that child execs, so retry for a moment.
    fn output_retrying(build: impl Fn() -> Command) -> Output {
        const ETXTBSY: i32 = 26;
        let mut attempts = 0;
        loop {
            match build().output() {
                Err(err) if err.raw_os_error() == Some(ETXTBSY) && attempts < 100 => {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                other => return other.expect("run the copied binary"),
            }
        }
    }

    /// A binary install: the executable in `bin/`, data in `data/`.
    struct Host {
        _dir: tempfile::TempDir,
        exe: PathBuf,
        data: PathBuf,
    }

    impl Host {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("bin");
            fs::create_dir(&bin).unwrap();
            let exe = bin.join("nanocloud");
            fs::copy(env!("CARGO_BIN_EXE_nanocloud"), &exe).unwrap();
            let data = dir.path().join("data");
            Self {
                _dir: dir,
                exe,
                data,
            }
        }

        /// Also creates the database, as a first server start would.
        fn with_database(self) -> Self {
            let (state, _) = bootstrap::bootstrap(&self.data, Overrides::default()).unwrap();
            drop(state);
            self
        }

        fn update(&self, server: &ReleaseServer, args: &[&str]) -> Output {
            self.update_with(server, args, &[])
        }

        fn update_with(
            &self,
            server: &ReleaseServer,
            args: &[&str],
            env: &[(&str, &str)],
        ) -> Output {
            output_retrying(|| {
                let mut command = Command::new(&self.exe);
                command
                    .arg("--data")
                    .arg(&self.data)
                    .arg("update")
                    .args(args)
                    .env(RELEASES_URL_ENV, server.api_url())
                    .env_remove("NANOCLOUD_DATA")
                    .env_remove(version::INSTALL_ENV)
                    .envs(env.iter().copied())
                    .stdin(Stdio::null());
                command
            })
        }

        fn sibling(&self, name: &str) -> PathBuf {
            self.exe.with_file_name(name)
        }
    }

    /// A stand-in for the binary of `version`.
    fn fake_binary(version: &str) -> Vec<u8> {
        format!("#!/bin/sh\necho 'nanocloud {version}'\n").into_bytes()
    }

    fn publish_newer(server: &ReleaseServer, checksum: Option<String>) {
        server.publish(
            NEWER,
            &platform(),
            tar_gz("nanocloud", &fake_binary(NEWER)),
            checksum,
        );
    }

    fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn stderr(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    fn code(output: &Output) -> i32 {
        output.status.code().expect("exited normally")
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn update_check_exits_3_when_a_newer_version_exists() {
        let host = Host::new();
        let server = ReleaseServer::start();
        publish_newer(&server, None);
        let original = fs::read(&host.exe).unwrap();

        let output = host.update(&server, &["--check"]);
        assert_eq!(code(&output), 3, "{output:?}");
        let out = stdout(&output);
        assert!(
            out.contains("Latest version  : 99.0.0, released 2027-01-15"),
            "{out}"
        );
        assert!(out.contains("Everything in 99.0.0"), "{out}");
        assert_eq!(fs::read(&host.exe).unwrap(), original);
    }

    #[test]
    fn update_check_exits_0_when_up_to_date() {
        let host = Host::new();
        let server = ReleaseServer::start();
        server.publish(
            "3.9.0",
            &platform(),
            tar_gz("nanocloud", &fake_binary("3.9.0")),
            None,
        );

        let output = host.update(&server, &["--check"]);
        assert_eq!(code(&output), 0, "{output:?}");
        assert!(stdout(&output).contains("NanoCloud is up to date."));
    }

    #[test]
    fn update_installs_the_new_binary_and_keeps_the_old_one() {
        let host = Host::new().with_database();
        let server = ReleaseServer::start();
        publish_newer(&server, None);
        let original = fs::read(&host.exe).unwrap();

        let output = host.update(&server, &["--yes"]);
        assert_eq!(code(&output), 0, "{output:?}");
        let out = stdout(&output);
        assert!(out.contains("Verifying SHA-256 … OK"), "{out}");
        assert!(out.contains("OK (it runs and reports 99.0.0)"), "{out}");
        assert!(out.contains("Installing … OK"), "{out}");

        assert_eq!(fs::read(&host.exe).unwrap(), fake_binary(NEWER));
        let mode = fs::metadata(&host.exe).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "executable: {mode:o}");
        assert_eq!(fs::read(host.sibling("nanocloud.old")).unwrap(), original);
        // Nothing else is left behind next to the binary.
        assert_eq!(
            files_in(host.exe.parent().unwrap()),
            ["nanocloud", "nanocloud.old"]
        );

        let backups = files_in(&host.data.join("backups"));
        assert!(
            backups
                .iter()
                .any(|name| name.starts_with("pre-update-99.0.0-") && name.ends_with(".db")),
            "{backups:?}"
        );
    }

    #[test]
    fn update_with_a_wrong_checksum_changes_nothing() {
        let host = Host::new();
        let server = ReleaseServer::start();
        publish_newer(&server, Some("00".repeat(32)));
        let original = fs::read(&host.exe).unwrap();

        let output = host.update(&server, &["--yes"]);
        assert_eq!(code(&output), 1, "{output:?}");
        let err = stderr(&output);
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(err.contains("Nothing was changed"), "{err}");
        assert_eq!(fs::read(&host.exe).unwrap(), original);
        assert_eq!(files_in(host.exe.parent().unwrap()), ["nanocloud"]);
    }

    #[test]
    fn update_without_a_terminal_or_yes_is_cancelled() {
        let host = Host::new();
        let server = ReleaseServer::start();
        publish_newer(&server, None);
        let original = fs::read(&host.exe).unwrap();

        let output = host.update(&server, &[]);
        assert_eq!(code(&output), 4, "{output:?}");
        assert!(stdout(&output).contains("Cancelled. Nothing was changed."));
        assert_eq!(fs::read(&host.exe).unwrap(), original);
    }

    #[test]
    fn update_to_an_unknown_version_is_refused() {
        let host = Host::new();
        let server = ReleaseServer::start();

        let output = host.update(&server, &["--version", "98.0.0", "--yes"]);
        assert_eq!(code(&output), 1, "{output:?}");
        assert!(
            stderr(&output).contains("there is no release 98.0.0"),
            "{output:?}"
        );
    }

    #[test]
    fn update_in_a_container_says_to_pull_a_new_image() {
        let host = Host::new();
        let server = ReleaseServer::start();
        publish_newer(&server, None);

        let output = host.update_with(&server, &["--yes"], &[(version::INSTALL_ENV, "docker")]);
        assert_eq!(code(&output), 5, "{output:?}");
        assert!(
            stdout(&output).contains("docker compose pull"),
            "{output:?}"
        );
        assert_eq!(server.api_hits(), 0);
    }

    #[test]
    fn legacy_v3_update_flag_still_updates() {
        let host = Host::new();
        let run = |args: &[&str]| {
            output_retrying(|| {
                let mut command = Command::new(&host.exe);
                command
                    .arg("--data")
                    .arg(&host.data)
                    .args(args)
                    .env_remove("NANOCLOUD_DATA")
                    // A container install answers without asking GitHub.
                    .env(version::INSTALL_ENV, "docker")
                    .stdin(Stdio::null());
                command
            })
        };

        let flag = run(&["--update"]);
        assert_eq!(code(&flag), 5, "{flag:?}");
        assert!(stdout(&flag).contains("docker compose pull"), "{flag:?}");

        // Options without a command are a usage error, not an update.
        let nothing = run(&[]);
        assert_eq!(code(&nothing), 2, "{nothing:?}");
        assert!(stderr(&nothing).contains("no command given"), "{nothing:?}");
        let both = run(&["--update", "backup"]);
        assert_eq!(code(&both), 2, "{both:?}");
    }

    #[test]
    fn rollback_swaps_back_to_the_previous_binary() {
        let host = Host::new();
        let server = ReleaseServer::start();
        let original = fs::read(&host.exe).unwrap();
        let previous = host.sibling("nanocloud.old");
        fs::write(&previous, fake_binary("3.9.0")).unwrap();
        fs::set_permissions(&previous, fs::Permissions::from_mode(0o755)).unwrap();

        let output = host.update(&server, &["--rollback", "--yes"]);
        assert_eq!(code(&output), 0, "{output:?}");
        assert!(
            stdout(&output).contains("Previous version  : 3.9.0"),
            "{output:?}"
        );
        assert_eq!(fs::read(&host.exe).unwrap(), fake_binary("3.9.0"));
        assert_eq!(fs::read(&previous).unwrap(), original);
    }

    #[test]
    fn rollback_fails_without_a_previous_binary() {
        let host = Host::new();
        let server = ReleaseServer::start();

        let output = host.update(&server, &["--rollback", "--yes"]);
        assert_eq!(code(&output), 1, "{output:?}");
        assert!(
            stderr(&output).contains("no previous version"),
            "{output:?}"
        );
    }
}
