//! A stand-in for the GitHub release API and its downloads, for testing
//! the update check and `nanocloud update` without the network.
//!
//! It is a minimal HTTP/1.1 server on a loopback port: every request gets
//! the response registered for its path (query strings are ignored), or
//! 404. Point NanoCloud at it with `NANOCLOUD_RELEASES_URL` (the CLI) or
//! [`super::TestApp::with_releases`] (the server).

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use serde_json::{Value, json};

/// The fake repository's path under the server.
const REPO: &str = "/repos/test/nanocloud";

/// A response: status and body.
type Route = (u16, Vec<u8>);

pub struct ReleaseServer {
    /// `http://127.0.0.1:<port>`.
    base: String,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    /// Requests to the release API (not downloads) so far.
    api_hits: Arc<AtomicUsize>,
    /// Published releases, newest last.
    releases: Mutex<Vec<Value>>,
}

/// What [`ReleaseServer::publish`] puts in a release.
pub struct Published {
    pub archive_name: String,
}

impl ReleaseServer {
    /// Starts the server on a free port. It runs until the test process
    /// exits.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(Mutex::new(HashMap::new()));
        let api_hits = Arc::new(AtomicUsize::new(0));

        let (shared_routes, shared_hits) = (routes.clone(), api_hits.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (routes, hits) = (shared_routes.clone(), shared_hits.clone());
                thread::spawn(move || answer(stream, &routes, &hits));
            }
        });

        let server = Self {
            base,
            routes,
            api_hits,
            releases: Mutex::new(Vec::new()),
        };
        // No releases yet: GitHub's answers for an empty repository.
        server.serve(&format!("{REPO}/releases"), 200, b"[]".to_vec());
        server
    }

    /// The value for `NANOCLOUD_RELEASES_URL`.
    pub fn api_url(&self) -> String {
        format!("{}{REPO}", self.base)
    }

    /// Requests to the API so far (downloads not counted).
    pub fn api_hits(&self) -> usize {
        self.api_hits.load(Ordering::SeqCst)
    }

    /// Registers the response for `path`.
    pub fn serve(&self, path: &str, status: u16, body: Vec<u8>) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_owned(), (status, body));
    }

    /// Publishes release `version` with `archive` (the bytes of
    /// `nanocloud-<version>-<platform>.tar.gz`) and a `SHA256SUMS` listing
    /// `checksum` for it (the real digest when `None`).
    pub fn publish(
        &self,
        version: &str,
        platform: &str,
        archive: Vec<u8>,
        checksum: Option<String>,
    ) -> Published {
        let tag = format!("v{version}");
        let archive_name = format!("nanocloud-{version}-{platform}.tar.gz");
        let downloads = format!("/download/{tag}");
        let digest = checksum.unwrap_or_else(|| nanocloud::hash::sha256_hex(&archive));
        let sums = format!("{digest}  {archive_name}\n");

        let release = json!({
            "tag_name": tag,
            "html_url": format!("https://example.invalid/releases/tag/{tag}"),
            "body": format!("## What's new\n\nEverything in {version}."),
            "published_at": "2027-01-15T10:00:00Z",
            "draft": false,
            "prerelease": version.contains('-'),
            "assets": [
                {
                    "name": archive_name,
                    "browser_download_url": format!("{}{downloads}/{archive_name}", self.base),
                    "size": archive.len(),
                },
                {
                    "name": "SHA256SUMS",
                    "browser_download_url": format!("{}{downloads}/SHA256SUMS", self.base),
                    "size": sums.len(),
                },
            ],
        });

        self.serve(&format!("{downloads}/{archive_name}"), 200, archive);
        self.serve(&format!("{downloads}/SHA256SUMS"), 200, sums.into_bytes());
        self.serve(
            &format!("{REPO}/releases/tags/{tag}"),
            200,
            release.to_string().into_bytes(),
        );

        let mut releases = self.releases.lock().unwrap();
        releases.push(release.clone());
        // GitHub lists the newest first.
        let list: Vec<&Value> = releases.iter().rev().collect();
        self.serve(
            &format!("{REPO}/releases"),
            200,
            serde_json::to_vec(&list).unwrap(),
        );
        if !version.contains('-') {
            self.serve(
                &format!("{REPO}/releases/latest"),
                200,
                release.to_string().into_bytes(),
            );
        }
        Published { archive_name }
    }
}

/// Reads one request and writes the registered response.
fn answer(stream: TcpStream, routes: &Mutex<HashMap<String, Route>>, api_hits: &AtomicUsize) {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    // Skip the headers; requests have no body.
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
        line.clear();
    }

    let target = request_line.split_whitespace().nth(1).unwrap_or("/");
    let path = target.split('?').next().unwrap_or(target);
    if path.starts_with(REPO) {
        api_hits.fetch_add(1, Ordering::SeqCst);
    }
    let (status, body) = routes
        .lock()
        .unwrap()
        .get(path)
        .cloned()
        .unwrap_or((404, br#"{"message":"Not Found"}"#.to_vec()));

    let mut stream = reader.into_inner();
    let head = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(&body));
}

/// A `.tar.gz` holding one executable file `name` with `contents`.
pub fn tar_gz(name: &str, contents: &[u8]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_size(contents.len() as u64);
    header.set_mode(0o755);
    tar.append_data(&mut header, name, contents).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}
