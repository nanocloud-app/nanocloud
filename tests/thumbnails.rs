//! Thumbnails, with the real helper process: the `nanocloud` binary built
//! for these tests.

use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use nanocloud::{
    thumbs::{
        EDGE, Key, Outcome, Status, Thumbnailer, ThumbnailerConfig,
        protocol::{self, PROTOCOL},
        render::{Kind, RenderError},
    },
    version,
};

const PHOTO: &[u8] = include_bytes!("fixtures/thumbnails/landscape.jpg");

/// Runs the helper over `requests`, then closes its input.
async fn helper(args: &[&str], requests: &[&[u8]]) -> Output {
    let mut input = Vec::new();
    for (id, data) in requests.iter().enumerate() {
        protocol::write_request(&mut input, id as u32, data)
            .await
            .unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_nanocloud"))
        .arg("thumbnail-worker")
        .args(args)
        // Neither logging nor a data directory that cannot work may matter.
        .env("RUST_LOG", "trace")
        .env("NANOCLOUD_DATA", "/dev/null/nowhere")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the nanocloud binary");
    // The helper may stop before it has read everything.
    let _ = child.stdin.take().unwrap().write_all(&input);
    child.wait_with_output().unwrap()
}

#[tokio::test]
async fn the_helper_answers_on_stdout_and_stops_at_the_end_of_its_input() {
    let output = helper(&[], &[PHOTO, b"not an image"]).await;
    assert!(output.status.success(), "{output:?}");

    let mut stdout = &output.stdout[..];
    let hello = protocol::read_hello(&mut stdout).await.unwrap();
    assert_eq!(hello.protocol, PROTOCOL);
    assert_eq!(hello.version, version::VERSION);

    let response = protocol::read_response(&mut stdout).await.unwrap();
    assert_eq!(response.id, 0);
    let thumb = response.result.expect("a thumbnail");
    assert_eq!(thumb.kind, Kind::Jpeg);
    let image = image::load_from_memory(&thumb.data).unwrap();
    assert_eq!((image.width(), image.height()), (EDGE, EDGE));

    let response = protocol::read_response(&mut stdout).await.unwrap();
    assert_eq!(response.id, 1);
    assert!(matches!(response.result, Err(RenderError::Unsupported)));
    assert!(stdout.is_empty(), "stray output: {stdout:?}");
}

/// The test-only payloads exist in debug builds.
#[cfg(debug_assertions)]
#[tokio::test]
async fn the_helper_ends_itself_when_an_image_uses_up_its_cpu_budget() {
    let output = helper(&["--cpu-budget", "1"], &[b"NC-TEST-SPIN"]).await;
    assert_eq!(
        output.status.code(),
        Some(nanocloud::thumbs::worker::EXIT_OVER_BUDGET),
        "{output:?}"
    );
}

// ── The server's side ────────────────────────────────────────────────

/// The helper as the server runs it, with a CPU budget a test can wait for.
fn config() -> ThumbnailerConfig {
    ThumbnailerConfig {
        program: env!("CARGO_BIN_EXE_nanocloud").into(),
        args: ["thumbnail-worker", "--cpu-budget", "1"]
            .map(Into::into)
            .to_vec(),
        ..ThumbnailerConfig::default()
    }
}

/// A folder of files to ask thumbnails of.
struct Files(tempfile::TempDir);

impl Files {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn add(&self, name: &str, content: &[u8]) -> Key {
        let path = self.0.path().join(name);
        fs::write(&path, content).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        Key::of(path, &metadata)
    }
}

async fn ask(thumbnails: &Thumbnailer, key: &Key) -> Outcome {
    let name = key.path.display().to_string();
    thumbnails.thumbnail(key.clone(), name).await
}

fn assert_thumbnail(outcome: Outcome, key: &Key) {
    let Outcome::Thumb { thumb, size, mtime } = outcome else {
        panic!("expected a thumbnail, got {outcome:?}");
    };
    assert_eq!((size, mtime), (key.size, key.mtime));
    assert_eq!(thumb.kind, Kind::Jpeg);
    let image = image::load_from_memory(&thumb.data).unwrap();
    assert_eq!((image.width(), image.height()), (EDGE, EDGE));
}

fn pid(thumbnails: &Thumbnailer) -> u32 {
    match thumbnails.status() {
        Status::Running { pid } => pid,
        status => panic!("no helper is running: {status:?}"),
    }
}

async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn one_helper_serves_one_file_after_another() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let text = files.add("text.jpg", b"not an image");
    let thumbnails = Thumbnailer::new(config());
    assert_eq!(thumbnails.status(), Status::Idle);

    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
    let first = pid(&thumbnails);
    assert!(matches!(
        ask(&thumbnails, &text).await,
        Outcome::NoThumbnail
    ));
    let (one, two) = tokio::join!(ask(&thumbnails, &photo), ask(&thumbnails, &photo));
    assert_thumbnail(one, &photo);
    assert_thumbnail(two, &photo);
    assert_eq!(pid(&thumbnails), first);
}

#[tokio::test]
async fn a_file_that_grew_is_answered_as_it_is_now() {
    let files = Files::new();
    let now = files.add("photo.jpg", PHOTO);
    let before = Key {
        size: 1,
        ..now.clone()
    };
    let thumbnails = Thumbnailer::new(config());
    assert_thumbnail(ask(&thumbnails, &before).await, &now);
}

#[tokio::test]
async fn a_missing_file_is_not_held_against_anyone() {
    let files = Files::new();
    let gone = files.add("gone.jpg", PHOTO);
    fs::remove_file(&gone.path).unwrap();
    let thumbnails = Thumbnailer::new(config());
    for _ in 0..10 {
        assert!(matches!(ask(&thumbnails, &gone).await, Outcome::Busy));
    }
    assert_eq!(thumbnails.status(), Status::Idle);
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn a_file_that_crashes_the_helper_is_not_tried_again() {
    let files = Files::new();
    let bad = files.add("bad.jpg", b"NC-TEST-ABORT");
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(config());

    assert!(matches!(ask(&thumbnails, &bad).await, Outcome::NoThumbnail));
    assert_eq!(thumbnails.status(), Status::Idle);
    // Remembered: no new helper for it.
    assert!(matches!(ask(&thumbnails, &bad).await, Outcome::NoThumbnail));
    assert_eq!(thumbnails.status(), Status::Idle);

    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn an_image_that_uses_up_the_cpu_budget_gets_no_thumbnail() {
    let files = Files::new();
    let thumbnails = Thumbnailer::new(config());
    // Such files do not count as failures of the helper: many of them do not
    // pause thumbnails.
    for number in 0..6 {
        let slow = files.add(&format!("slow{number}.jpg"), b"NC-TEST-SPIN");
        assert!(matches!(
            ask(&thumbnails, &slow).await,
            Outcome::NoThumbnail
        ));
        assert_eq!(thumbnails.status(), Status::Idle);
    }
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn a_helper_that_keeps_failing_pauses_thumbnails() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(config());

    for number in 0..5 {
        assert!(!matches!(thumbnails.status(), Status::Paused { .. }));
        let bad = files.add(&format!("bad{number}.jpg"), b"NC-TEST-ABORT");
        assert!(matches!(ask(&thumbnails, &bad).await, Outcome::NoThumbnail));
    }
    let Status::Paused { until } = thumbnails.status() else {
        panic!("not paused: {:?}", thumbnails.status());
    };
    assert!(until > Instant::now() + Duration::from_secs(9 * 60));
    assert!(matches!(ask(&thumbnails, &photo).await, Outcome::Busy));

    // Switching thumbnails off and on again ends the pause.
    thumbnails.switch_off().await;
    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
}

#[tokio::test]
async fn an_idle_helper_is_stopped_and_started_again_when_needed() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(ThumbnailerConfig {
        idle_exit: Duration::from_millis(300),
        ..config()
    });

    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
    let first = pid(&thumbnails);
    wait_until("the helper stops", || thumbnails.status() == Status::Idle).await;
    #[cfg(target_os = "linux")]
    assert!(!std::path::Path::new(&format!("/proc/{first}")).exists());

    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
    assert_ne!(pid(&thumbnails), first);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_helper_runs_at_the_lowest_priority_under_its_own_name() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(config());
    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
    let pid = pid(&thumbnails);

    // Every thread of it.
    for task in fs::read_dir(format!("/proc/{pid}/task")).unwrap() {
        let stat = fs::read_to_string(task.unwrap().path().join("stat")).unwrap();
        // "id (name) state …"; the nice value is the 19th field.
        let (_, rest) = stat.rsplit_once(')').unwrap();
        assert_eq!(rest.split_whitespace().nth(16), Some("19"), "{stat}");
    }
    let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap();
    assert_eq!(name.trim_end(), "nanocloud-thumb");
}

#[cfg(unix)]
#[tokio::test]
async fn a_helper_killed_while_idle_is_replaced() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(config());
    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
    let first = pid(&thumbnails);

    let killed = Command::new("kill")
        .args(["-9", &first.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    // The signal takes a moment to arrive.
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_thumbnail(ask(&thumbnails, &photo).await, &photo);
    assert_ne!(pid(&thumbnails), first);
}

/// A stand-in helper: says hello as release `version`, then does nothing.
#[cfg(unix)]
fn silent_helper(version: &str) -> ThumbnailerConfig {
    let hello = format!(r"NCTW\001\000\{:03o}{version}", version.len());
    ThumbnailerConfig {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!("printf '{hello}'; exec sleep 60").into(),
        ],
        ..ThumbnailerConfig::default()
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_replaced_program_needs_a_restart() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(silent_helper("999.0.0"));
    for _ in 0..2 {
        assert!(matches!(
            ask(&thumbnails, &photo).await,
            Outcome::RestartNeeded
        ));
        assert_eq!(thumbnails.status(), Status::RestartNeeded);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_helper_that_stops_responding_is_killed() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(ThumbnailerConfig {
        job_timeout: Duration::from_millis(500),
        ..silent_helper(version::VERSION)
    });
    // Not remembered as the file's fault: the next request tries again.
    for _ in 0..2 {
        assert!(matches!(ask(&thumbnails, &photo).await, Outcome::Busy));
        wait_until("the helper is gone", || thumbnails.status() == Status::Idle).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn waiting_requests_are_answered_when_thumbnails_stop() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = std::sync::Arc::new(Thumbnailer::new(silent_helper(version::VERSION)));

    for shut_down in [false, true] {
        let waiting = tokio::spawn({
            let (thumbnails, photo) = (std::sync::Arc::clone(&thumbnails), photo.clone());
            async move { ask(&thumbnails, &photo).await }
        });
        wait_until("the job starts", || {
            matches!(thumbnails.status(), Status::Running { .. })
        })
        .await;
        let start = Instant::now();
        if shut_down {
            thumbnails.shut_down().await;
        } else {
            thumbnails.switch_off().await;
        }
        assert!(matches!(waiting.await.unwrap(), Outcome::Busy));
        assert_eq!(thumbnails.status(), Status::Idle);
        assert!(start.elapsed() < Duration::from_secs(10));
    }
    // After a shutdown nothing starts again.
    assert!(matches!(ask(&thumbnails, &photo).await, Outcome::Busy));
    assert_eq!(thumbnails.status(), Status::Idle);
}

#[cfg(unix)]
#[tokio::test]
async fn a_request_does_not_wait_forever() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(ThumbnailerConfig {
        max_wait: Duration::from_millis(300),
        ..silent_helper(version::VERSION)
    });
    assert!(matches!(ask(&thumbnails, &photo).await, Outcome::Busy));
    thumbnails.shut_down().await;
}

#[tokio::test]
async fn a_helper_that_cannot_start_pauses_thumbnails() {
    let files = Files::new();
    let photo = files.add("photo.jpg", PHOTO);
    let thumbnails = Thumbnailer::new(ThumbnailerConfig {
        program: files.0.path().join("no-such-program"),
        ..config()
    });
    for _ in 0..5 {
        assert!(matches!(ask(&thumbnails, &photo).await, Outcome::Busy));
    }
    assert!(matches!(thumbnails.status(), Status::Paused { .. }));
}
