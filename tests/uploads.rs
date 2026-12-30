//! Uploads: chunked sessions (in any order, in parallel, resumed after a
//! restart), small files in one request, ownership, and never overwriting.

mod common;

use std::{fs, path::Path, time::Duration};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use common::{TestApp, TestResponse, json_request};
use nanocloud::{
    db::{settings, users::Role},
    perms::Permissions,
    upload::MIN_CHUNK_SIZE,
};
use serde_json::{Value, json};

/// The chunk size used by these tests (the smallest allowed).
const CHUNK: usize = MIN_CHUNK_SIZE as usize;

async fn app() -> TestApp {
    let app = TestApp::new().with_admin().await;
    fs::create_dir_all(storage(&app).join("Photos")).unwrap();
    app
}

fn storage(app: &TestApp) -> &Path {
    app.state.storage.root()
}

fn uploads_dir(app: &TestApp) -> std::path::PathBuf {
    app.state.uploads.dir().to_owned()
}

/// Test data that differs at every position, so misplaced chunks show.
fn data(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// `cookie`: `None` sends the admin's session, `Some("")` none at all.
fn with_cookie(
    builder: axum::http::request::Builder,
    cookie: Option<&str>,
) -> axum::http::request::Builder {
    match cookie {
        Some(cookie) => builder.header(header::COOKIE, cookie),
        None => builder,
    }
}

async fn open_as(app: &TestApp, cookie: Option<&str>, body: Value) -> TestResponse {
    let request = with_cookie(json_request("/api/v1/uploads"), cookie)
        .body(Body::from(body.to_string()))
        .unwrap();
    app.send(request).await
}

async fn open(app: &TestApp, name: &str, size: usize, fingerprint: &str) -> TestResponse {
    let body = json!({
        "path": "Photos", "name": name, "size": size,
        "fingerprint": fingerprint, "chunkSize": CHUNK, "mtime": 1_000_000_000,
    });
    open_as(app, None, body).await
}

async fn put_chunk_as(
    app: &TestApp,
    cookie: Option<&str>,
    id: &str,
    index: usize,
    bytes: &[u8],
) -> TestResponse {
    let request = with_cookie(
        Request::put(format!("/api/v1/uploads/{id}/chunks/{index}")),
        cookie,
    )
    .header(header::CONTENT_LENGTH, bytes.len())
    .body(Body::from(bytes.to_vec()))
    .unwrap();
    app.send(request).await
}

async fn put_chunk(app: &TestApp, id: &str, index: usize, file: &[u8]) -> TestResponse {
    let end = ((index + 1) * CHUNK).min(file.len());
    put_chunk_as(app, None, id, index, &file[index * CHUNK..end]).await
}

async fn complete_as(app: &TestApp, cookie: Option<&str>, id: &str) -> TestResponse {
    let request = with_cookie(
        Request::post(format!("/api/v1/uploads/{id}/complete")),
        cookie,
    )
    .body(Body::empty())
    .unwrap();
    app.send(request).await
}

async fn complete(app: &TestApp, id: &str) -> TestResponse {
    complete_as(app, None, id).await
}

async fn status_as(app: &TestApp, cookie: Option<&str>, id: &str) -> TestResponse {
    let request = with_cookie(Request::get(format!("/api/v1/uploads/{id}")), cookie)
        .body(Body::empty())
        .unwrap();
    app.send(request).await
}

async fn cancel(app: &TestApp, id: &str) -> TestResponse {
    let request = Request::delete(format!("/api/v1/uploads/{id}"))
        .body(Body::empty())
        .unwrap();
    app.send(request).await
}

async fn upload_whole(app: &TestApp, query: &str, bytes: &[u8]) -> TestResponse {
    let request = Request::post(format!("/api/v1/uploads/file?{query}"))
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes.to_vec()))
        .unwrap();
    app.send(request).await
}

fn id_of(response: &TestResponse) -> String {
    response.json()["id"].as_str().unwrap().to_owned()
}

fn error_code(response: &TestResponse) -> String {
    response.json()["error"]["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn enable_public_uploads(app: &TestApp) {
    app.state
        .db
        .write(|tx| {
            settings::PUBLIC_ENABLED.set(tx, &true)?;
            let upload_only = Permissions {
                upload: true,
                ..Permissions::NONE
            };
            settings::PUBLIC_PERMISSIONS.set(tx, &upload_only)
        })
        .await
        .unwrap();
}

async fn user(app: &TestApp, name: &str) -> String {
    app.create_user(name, "user-password", Role::User, Permissions::ALL)
        .await;
    app.login(name, "user-password")
        .await
        .session_cookie()
        .unwrap()
}

// -------------------------------------------------------------- chunked ---

#[tokio::test]
async fn out_of_order_chunks_produce_the_exact_file() {
    let app = app().await;
    let file = data(3 * CHUNK + 1000);
    let response = open(&app, "a.bin", file.len(), "fp-a").await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    let session = response.json();
    assert_eq!(session["resumed"], false);
    assert_eq!(session["totalChunks"], 4);
    assert_eq!(session["chunkSize"], CHUNK);
    assert_eq!(session["path"], "Photos/a.bin");
    let id = id_of(&response);

    for index in [3, 1, 0] {
        let response = put_chunk(&app, &id, index, &file).await;
        assert_eq!(
            response.status,
            StatusCode::NO_CONTENT,
            "{}",
            response.text()
        );
    }
    let status = status_as(&app, None, &id).await.json();
    assert_eq!(status["received"], json!([[0, 1], [3, 3]]));
    assert_eq!(status["bytesReceived"], 2 * CHUNK + 1000);
    assert_eq!(status["complete"], false);

    // Completing early is refused, and changes nothing.
    let early = complete(&app, &id).await;
    assert_eq!(early.status, StatusCode::CONFLICT);
    assert!(early.text().contains("1 chunk(s)"), "{}", early.text());

    put_chunk(&app, &id, 2, &file).await;
    let done = complete(&app, &id).await;
    assert_eq!(done.status, StatusCode::CREATED, "{}", done.text());
    let body = done.json();
    assert_eq!(body["path"], "Photos/a.bin");
    assert_eq!(body["entry"]["size"], file.len());
    assert_eq!(body["entry"]["mtime"], 1_000_000_000);
    assert_eq!(fs::read(storage(&app).join("Photos/a.bin")).unwrap(), file);

    // The session and its temp file are gone.
    assert_eq!(
        status_as(&app, None, &id).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(fs::read_dir(uploads_dir(&app)).unwrap().count(), 0);
}

#[tokio::test]
async fn parallel_chunks_are_all_recorded() {
    let app = app().await;
    let file = data(8 * CHUNK);
    let id = id_of(&open(&app, "p.bin", file.len(), "fp-p").await);
    let sends = (0..8).map(|index| put_chunk(&app, &id, index, &file));
    for response in futures_util::future::join_all(sends).await {
        assert_eq!(
            response.status,
            StatusCode::NO_CONTENT,
            "{}",
            response.text()
        );
    }
    assert_eq!(complete(&app, &id).await.status, StatusCode::CREATED);
    assert_eq!(fs::read(storage(&app).join("Photos/p.bin")).unwrap(), file);
}

#[tokio::test]
async fn a_repeated_chunk_is_accepted_without_rewriting() {
    let app = app().await;
    let file = data(2 * CHUNK);
    let id = id_of(&open(&app, "r.bin", file.len(), "fp-r").await);
    put_chunk(&app, &id, 0, &file).await;
    // A retry after a lost response: same answer, the data is not read.
    let retry = put_chunk_as(&app, None, &id, 0, &vec![0xff; CHUNK]).await;
    assert_eq!(retry.status, StatusCode::NO_CONTENT);
    put_chunk(&app, &id, 1, &file).await;
    complete(&app, &id).await;
    assert_eq!(fs::read(storage(&app).join("Photos/r.bin")).unwrap(), file);
}

#[tokio::test]
async fn chunk_with_a_wrong_length_or_index_is_rejected() {
    let app = app().await;
    let file = data(CHUNK + 10);
    let id = id_of(&open(&app, "l.bin", file.len(), "fp-l").await);

    let short = put_chunk_as(&app, None, &id, 0, &file[..100]).await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST, "{}", short.text());
    let long = put_chunk_as(&app, None, &id, 1, &file[..100]).await;
    assert_eq!(long.status, StatusCode::BAD_REQUEST);
    let missing = put_chunk_as(&app, None, &id, 2, &file[..10]).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert!(missing.text().contains("no chunk 2"), "{}", missing.text());

    // A body longer than its Content-Length claims is cut off by the
    // HTTP layer; a lying Content-Length with a short body is caught.
    let request = Request::put(format!("/api/v1/uploads/{id}/chunks/1"))
        .header(header::CONTENT_LENGTH, 10)
        .body(Body::from(vec![1u8; 4]))
        .unwrap();
    assert_eq!(app.send(request).await.status, StatusCode::BAD_REQUEST);

    let status = status_as(&app, None, &id).await.json();
    assert_eq!(status["received"], json!([]), "nothing was recorded");
}

#[tokio::test]
async fn chunk_with_a_wrong_checksum_is_rejected() {
    let app = app().await;
    let file = data(CHUNK);
    let id = id_of(&open(&app, "c.bin", file.len(), "fp-c").await);
    let send = |crc: String| {
        let request = Request::put(format!("/api/v1/uploads/{id}/chunks/0"))
            .header(header::CONTENT_LENGTH, file.len())
            .header("x-chunk-crc32c", crc)
            .body(Body::from(file.clone()))
            .unwrap();
        app.send(request)
    };
    let correct = format!("{:08x}", crc32c::crc32c(&file));
    assert_eq!(
        send("00000000".into()).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(send("zz".into()).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(send(correct).await.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn an_upload_resumes_after_a_restart() {
    let app = app().await;
    let file = data(3 * CHUNK);
    let id = id_of(&open(&app, "big.bin", file.len(), "fp-big").await);
    put_chunk(&app, &id, 0, &file).await;
    put_chunk(&app, &id, 2, &file).await;

    let app = app.restart();
    // Offering the same file again finds the session.
    let again = open(&app, "big.bin", file.len(), "fp-big").await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text());
    assert_eq!(again.json()["resumed"], true);
    assert_eq!(id_of(&again), id);
    assert_eq!(again.json()["received"], json!([[0, 0], [2, 2]]));

    put_chunk(&app, &id, 1, &file).await;
    assert_eq!(complete(&app, &id).await.status, StatusCode::CREATED);
    assert_eq!(
        fs::read(storage(&app).join("Photos/big.bin")).unwrap(),
        file
    );

    // A different file (fingerprint) with the same name is a new session.
    let other = open(&app, "big.bin", file.len(), "fp-other").await;
    assert_eq!(other.status, StatusCode::CONFLICT, "the name is taken now");
}

#[tokio::test]
async fn only_one_of_two_uploads_to_the_same_name_succeeds() {
    let app = app().await;
    let (first, second) = (data(CHUNK), vec![7u8; CHUNK]);
    let a = id_of(&open(&app, "same.bin", CHUNK, "fp-1").await);
    let b = id_of(&open(&app, "same.bin", CHUNK, "fp-2").await);
    put_chunk(&app, &a, 0, &first).await;
    put_chunk(&app, &b, 0, &second).await;

    let (ra, rb) = tokio::join!(complete(&app, &a), complete(&app, &b));
    let mut statuses = [ra.status, rb.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::CREATED, StatusCode::CONFLICT]);
    let winner = if ra.status == StatusCode::CREATED {
        &first
    } else {
        &second
    };
    assert_eq!(
        &fs::read(storage(&app).join("Photos/same.bin")).unwrap(),
        winner
    );

    // The loser's session is kept (nothing uploaded is lost) until it is
    // cancelled.
    let loser = if ra.status == StatusCode::CREATED {
        &b
    } else {
        &a
    };
    assert_eq!(status_as(&app, None, loser).await.json()["complete"], true);
    assert_eq!(cancel(&app, loser).await.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn cancelling_an_upload_frees_disk_space() {
    let app = app().await;
    let id = id_of(&open(&app, "x.bin", 4 * CHUNK, "fp-x").await);
    let part = uploads_dir(&app).join(format!("{id}.part"));
    assert_eq!(
        fs::metadata(&part).unwrap().len(),
        4 * CHUNK as u64,
        "reserved"
    );
    assert_eq!(cancel(&app, &id).await.status, StatusCode::NO_CONTENT);
    assert!(!part.exists());
    assert_eq!(cancel(&app, &id).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        put_chunk_as(&app, None, &id, 0, &[0; CHUNK]).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn upload_name_and_destination_are_checked_before_any_data() {
    let app = app().await;
    fs::write(storage(&app).join("Photos/taken.jpg"), "x").unwrap();
    let taken = open(&app, "taken.jpg", 10, "fp").await;
    assert_eq!(taken.status, StatusCode::CONFLICT);

    let open_to = |path: &str, name: &str| {
        let body = json!({ "path": path, "name": name, "size": 10, "fingerprint": "fp" });
        open_as(&app, None, body)
    };
    assert_eq!(open_to("Nope", "a").await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        open_to(".nanocloud", "a").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        open_to("Photos", "a/b").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        open_to("Photos", "..").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(open_to("../x", "a").await.status, StatusCode::BAD_REQUEST);

    let huge = json!({ "path": "", "name": "huge", "size": u64::MAX / 2, "fingerprint": "fp" });
    assert_eq!(
        open_as(&app, None, huge).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // 32 TiB: a valid plan (32 MiB chunks), but no test machine has room.
    let no_room = json!({ "path": "", "name": "big", "size": 1u64 << 45, "fingerprint": "fp" });
    let response = open_as(&app, None, no_room).await;
    assert_eq!(
        response.status,
        StatusCode::INSUFFICIENT_STORAGE,
        "{}",
        response.text()
    );
    assert_eq!(fs::read_dir(uploads_dir(&app)).unwrap().count(), 0);
}

#[tokio::test]
async fn upload_creates_missing_folders_when_asked() {
    let app = app().await;
    let body = json!({
        "path": "Trip/Day 1", "name": "a.jpg", "size": 3,
        "fingerprint": "fp", "createFolders": true,
    });
    let id = id_of(&open_as(&app, None, body).await);
    put_chunk_as(&app, None, &id, 0, b"abc").await;
    let done = complete(&app, &id).await;
    assert_eq!(done.status, StatusCode::CREATED, "{}", done.text());
    assert_eq!(
        fs::read(storage(&app).join("Trip/Day 1/a.jpg")).unwrap(),
        b"abc"
    );
}

#[tokio::test]
async fn empty_file_upload_needs_no_chunks() {
    let app = app().await;
    let response = open(&app, "empty.txt", 0, "fp-empty").await;
    assert_eq!(response.json()["totalChunks"], 0);
    assert_eq!(response.json()["complete"], true);
    let id = id_of(&response);
    assert_eq!(complete(&app, &id).await.status, StatusCode::CREATED);
    assert_eq!(
        fs::read(storage(&app).join("Photos/empty.txt")).unwrap(),
        b""
    );
}

// ------------------------------------------------------------ ownership ---

#[tokio::test]
async fn uploads_are_private_to_their_owner() {
    let app = app().await;
    let bob = user(&app, "bob").await;
    let id = id_of(&open(&app, "mine.bin", 10, "fp").await);

    // For anyone else the session does not exist.
    assert_eq!(
        status_as(&app, Some(&bob), &id).await.status,
        StatusCode::NOT_FOUND
    );
    let bob_put = put_chunk_as(&app, Some(&bob), &id, 0, &[0; 10]).await;
    assert_eq!(bob_put.status, StatusCode::NOT_FOUND);
    let bob_complete = complete_as(&app, Some(&bob), &id).await;
    assert_eq!(bob_complete.status, StatusCode::NOT_FOUND);

    // Bob offering the same file gets his own session.
    let body = json!({ "path": "Photos", "name": "mine.bin", "size": 10, "fingerprint": "fp" });
    let bobs = open_as(&app, Some(&bob), body).await;
    assert_eq!(bobs.status, StatusCode::CREATED);
    assert_ne!(id_of(&bobs), id);

    // Malformed IDs are simply not found.
    assert_eq!(
        status_as(&app, None, "../../etc").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn visitors_reach_their_upload_by_its_id() {
    let app = app().await;
    enable_public_uploads(&app).await;
    let body = json!({ "path": "Photos", "name": "pub.bin", "size": 5, "fingerprint": "fp" });
    let response = open_as(&app, Some(""), body.clone()).await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    let id = id_of(&response);

    // No resuming by fingerprint for the public: that would let any
    // visitor take over another's upload.
    let again = open_as(&app, Some(""), body).await;
    assert_eq!(again.status, StatusCode::CREATED);
    assert_ne!(id_of(&again), id);

    // The admin cannot reach a public session, and vice versa.
    assert_eq!(
        status_as(&app, None, &id).await.status,
        StatusCode::NOT_FOUND
    );
    let admins = id_of(&open(&app, "adm.bin", 5, "fp").await);
    assert_eq!(
        status_as(&app, Some(""), &admins).await.status,
        StatusCode::NOT_FOUND
    );

    assert_eq!(
        put_chunk_as(&app, Some(""), &id, 0, b"hello").await.status,
        StatusCode::NO_CONTENT
    );
    let done = complete_as(&app, Some(""), &id).await;
    assert_eq!(done.status, StatusCode::CREATED, "{}", done.text());
    assert_eq!(
        fs::read(storage(&app).join("Photos/pub.bin")).unwrap(),
        b"hello"
    );
}

#[tokio::test]
async fn uploading_needs_the_upload_permission() {
    let app = app().await;
    app.create_user("viewer", "user-password", Role::User, Permissions::NONE)
        .await;
    let viewer = app
        .login("viewer", "user-password")
        .await
        .session_cookie()
        .unwrap();
    let body = json!({ "path": "Photos", "name": "v.bin", "size": 5, "fingerprint": "fp" });
    assert_eq!(
        open_as(&app, Some(&viewer), body).await.status,
        StatusCode::FORBIDDEN
    );
    let request = Request::post("/api/v1/uploads/file?path=Photos&name=v.txt")
        .header(header::COOKIE, &viewer)
        .header(header::CONTENT_LENGTH, 2)
        .body(Body::from("hi"))
        .unwrap();
    assert_eq!(app.send(request).await.status, StatusCode::FORBIDDEN);

    // Read-only mode does not apply to admins.
    app.state
        .db
        .write(|tx| settings::READ_ONLY.set(tx, &true))
        .await
        .unwrap();
    assert_eq!(
        upload_whole(&app, "path=Photos&name=ro.txt", b"x")
            .await
            .status,
        StatusCode::CREATED
    );
}

// ---------------------------------------------------------------- whole ---

#[tokio::test]
async fn small_files_upload_in_one_request() {
    let app = app().await;
    let response = upload_whole(&app, "path=Photos&name=note.txt&mtime=1000000000", b"hi").await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    let body = response.json();
    assert_eq!(body["path"], "Photos/note.txt");
    assert_eq!(body["entry"]["size"], 2);
    assert_eq!(body["entry"]["mtime"], 1_000_000_000);
    assert_eq!(
        fs::read(storage(&app).join("Photos/note.txt")).unwrap(),
        b"hi"
    );

    // Never overwrites.
    let again = upload_whole(&app, "path=Photos&name=note.txt", b"bye").await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(error_code(&again), "conflict");
    assert_eq!(
        fs::read(storage(&app).join("Photos/note.txt")).unwrap(),
        b"hi"
    );

    // Folders on demand.
    let nested = upload_whole(&app, "path=New/Sub&name=n.txt&createFolders=1", b"n").await;
    assert_eq!(nested.status, StatusCode::CREATED, "{}", nested.text());
    assert!(storage(&app).join("New/Sub/n.txt").is_file());

    // Too large for one request.
    let request = Request::post("/api/v1/uploads/file?path=Photos&name=big.bin")
        .header(header::CONTENT_LENGTH, 8 * 1024 * 1024 + 1)
        .body(Body::empty())
        .unwrap();
    let response = app.send(request).await;
    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(&response), "payload_too_large");

    // A whole upload larger than the JSON body limit works (streamed).
    let big = data(3 * 1024 * 1024);
    let response = upload_whole(&app, "path=Photos&name=3mb.bin", &big).await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    assert_eq!(fs::read(storage(&app).join("Photos/3mb.bin")).unwrap(), big);

    // No temp files are left behind, whatever happened.
    assert_eq!(fs::read_dir(uploads_dir(&app)).unwrap().count(), 0);
}

// -------------------------------------------------------------- janitor ---

#[tokio::test]
async fn stale_uploads_and_orphaned_files_are_cleaned_up() {
    let app = app().await;
    let stale = id_of(&open(&app, "stale.bin", 10, "fp-s").await);
    let fresh = id_of(&open(&app, "fresh.bin", 10, "fp-f").await);
    // Make one session look a day and a half old.
    let cutoff_age = 36 * 3600;
    let stale_id = stale.clone();
    app.state
        .db
        .write(move |tx| {
            tx.execute(
                "UPDATE uploads SET updated_at = updated_at - ?2 WHERE id = ?1",
                rusqlite::params![stale_id, cutoff_age],
            )
        })
        .await
        .unwrap();
    // An orphan: a temp file without a session, old enough to remove.
    let orphan = uploads_dir(&app).join(format!("{}.part", "a".repeat(32)));
    let file = fs::File::create(&orphan).unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    drop(file);
    // A young one is left alone (its session may be about to be recorded).
    let young = uploads_dir(&app).join(format!("{}.part", "b".repeat(32)));
    fs::write(&young, "").unwrap();

    use nanocloud::upload::session;
    assert_eq!(session::expire_stale(&app.state).await.unwrap(), 1);
    assert_eq!(session::remove_orphans(&app.state).await.unwrap(), 1);

    assert_eq!(
        status_as(&app, None, &stale).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(!uploads_dir(&app).join(format!("{stale}.part")).exists());
    assert_eq!(status_as(&app, None, &fresh).await.status, StatusCode::OK);
    assert!(!orphan.exists());
    assert!(young.exists());
}

// ---------------------------------------------------------------- modes ---

/// `new_file_mode` and `new_dir_mode` apply to uploads and new folders,
/// whatever the umask; existing items are left alone.
#[cfg(unix)]
#[tokio::test]
async fn uploaded_items_get_the_configured_modes() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(data_dir.join("storage/Photos")).unwrap();
    fs::write(data_dir.join("storage/old.txt"), "old").unwrap();
    fs::set_permissions(
        data_dir.join("storage/old.txt"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::write(
        data_dir.join("config.toml"),
        "new_file_mode = \"0660\"\nnew_dir_mode = \"0770\"\n",
    )
    .unwrap();
    let app = TestApp::start(tmp).with_admin().await;
    let mode = |path: &str| {
        fs::metadata(storage(&app).join(path))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };

    let response = upload_whole(&app, "path=Photos&name=new.txt", b"hi").await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    assert_eq!(mode("Photos/new.txt"), 0o660);

    let response = app
        .post_json(
            "/api/v1/fs/mkdir",
            json!({"path": "Photos", "name": "Trip"}),
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    assert_eq!(mode("Photos/Trip"), 0o770);

    // Untouched: the folder that existed, and the file copied in by hand.
    assert_eq!(mode("old.txt"), 0o600);
}
