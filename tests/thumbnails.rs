//! Thumbnails, with the real helper process: the `nanocloud` binary built
//! for these tests.

use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

use nanocloud::{
    thumbs::{
        EDGE,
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
