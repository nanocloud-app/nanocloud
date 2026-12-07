//! Sending stored files: downloads and media streaming.
//!
//! One function, [`respond`], turns an open file into an HTTP response. It
//! applies:
//!
//! * conditional requests ([`conditional`]): `304` when the browser's copy
//!   is current, and `If-Range` for safely resumed downloads;
//! * byte ranges ([`range`]): `206` for seeking in videos and resuming
//!   downloads, `416` past the end;
//! * the content type and inline-vs-attachment policy ([`mime`]);
//! * the optional rate limits ([`ratelimit`]).
//!
//! The body is read in 64 KiB pieces as the network takes them, so memory
//! use is the same for a 1 KB file and a 50 GB one. When the client goes
//! away, the response is dropped and reading stops.
//!
//! Responses are `Cache-Control: private, no-cache`: only the visitor's own
//! browser may keep a copy (fixing v3 defect #10, which marked files
//! `public`), and it checks back (a cheap `304`) before reusing it, since
//! files can change or be deleted at any time.

pub mod conditional;
pub mod mime;
pub mod range;
pub mod ratelimit;

use std::{io, io::SeekFrom, sync::Arc};

use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};
use tokio_util::io::ReaderStream;

pub use ratelimit::DownloadThrottle;
use ratelimit::{Bucket, ByteStream};

use self::{conditional::Validators, mime::Disposition, range::RangeRequest};

/// Size of each read from the file (and of each piece sent).
const READ_BUFFER: usize = 64 * 1024;

const CACHE_CONTROL: HeaderValue = HeaderValue::from_static("private, no-cache");

/// For files shown in the browser. Media and images may load from the file
/// itself; nothing else may load, and no script may run. Same-origin
/// framing stays possible, for in-app previews.
const INLINE_CSP: HeaderValue = HeaderValue::from_static(
    "default-src 'none'; img-src 'self'; media-src 'self'; object-src 'self'; \
     style-src 'unsafe-inline'; frame-ancestors 'self'",
);

/// A file to send, and how.
pub struct Outgoing {
    pub file: File,
    /// The name the browser shows and saves the file under.
    pub name: String,
    /// Save rather than show, whatever the type.
    pub download: bool,
    /// A `HEAD` request: headers only.
    pub head_only: bool,
    /// Rate limits to obey (see [`DownloadThrottle::buckets`]).
    pub limits: Vec<Arc<Bucket>>,
}

/// Builds the response for `outgoing`, honouring the request's `Range` and
/// conditional headers.
pub async fn respond(outgoing: Outgoing, request: &HeaderMap) -> io::Result<Response> {
    let Outgoing {
        mut file,
        name,
        download,
        head_only,
        limits,
    } = outgoing;

    let metadata = file.metadata().await?;
    let size = metadata.len();
    let validators = Validators::new(size, metadata.modified().ok());

    let mut headers = HeaderMap::new();
    headers.insert(header::ETAG, validators.etag());
    if let Some(last_modified) = validators.last_modified() {
        headers.insert(header::LAST_MODIFIED, last_modified);
    }
    headers.insert(header::CACHE_CONTROL, CACHE_CONTROL);

    let mime = match mime::from_name(&name) {
        Some(mime) => mime,
        None => mime::sniff(&read_head(&mut file).await?),
    };
    let disposition = mime::disposition(mime, download);
    headers.insert(
        header::CONTENT_TYPE,
        header_value(&mime::content_type(mime))?,
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        header_value(&mime::content_disposition(disposition, &name))?,
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if disposition == Disposition::Inline {
        headers.insert(header::CONTENT_SECURITY_POLICY, INLINE_CSP);
        headers.insert(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("SAMEORIGIN"),
        );
    }

    // Checked only now so that a 304 repeats the type, disposition and
    // policy of a full answer: browsers copy a 304's headers onto their
    // cached copy (see `api::security`).
    if validators.not_modified(request) {
        return Ok((StatusCode::NOT_MODIFIED, headers).into_response());
    }

    let (status, start, length) = match requested_range(request, &validators, size) {
        RangeRequest::Full => (StatusCode::OK, 0, size),
        RangeRequest::Partial(range) => {
            let content_range = format!("bytes {}-{}/{size}", range.start, range.end);
            headers.insert(header::CONTENT_RANGE, header_value(&content_range)?);
            (StatusCode::PARTIAL_CONTENT, range.start, range.byte_count())
        }
        RangeRequest::Unsatisfiable => return Ok(range_not_satisfiable(size)),
    };
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));

    let body = if head_only || length == 0 {
        Body::empty()
    } else {
        file.seek(SeekFrom::Start(start)).await?;
        let chunks: ByteStream =
            Box::pin(ReaderStream::with_capacity(file.take(length), READ_BUFFER));
        Body::from_stream(ratelimit::throttle(chunks, limits))
    };
    Ok((status, headers, body).into_response())
}

/// The range to send. A `Range` is ignored when `If-Range` says the
/// client's partial copy is of another version.
fn requested_range(request: &HeaderMap, validators: &Validators, size: u64) -> RangeRequest {
    match request.get(header::RANGE).map(HeaderValue::to_str) {
        Some(Ok(value)) if validators.range_allowed(request) => range::parse(value, size),
        _ => RangeRequest::Full,
    }
}

/// `416`, with the file size so the client can ask again correctly.
fn range_not_satisfiable(size: u64) -> Response {
    let body = json!({ "error": {
        "code": "range_not_satisfiable",
        "message": "The requested range lies beyond the end of the file.",
    }});
    (
        StatusCode::RANGE_NOT_SATISFIABLE,
        [
            (header::CONTENT_RANGE, format!("bytes */{size}")),
            (header::CACHE_CONTROL, "private, no-cache".to_owned()),
        ],
        axum::Json(body),
    )
        .into_response()
}

/// The first bytes of the file, for sniffing its type. The file position
/// is left wherever reading stopped; [`respond`] seeks before sending.
async fn read_head(file: &mut File) -> io::Result<Vec<u8>> {
    let mut head = Vec::with_capacity(mime::SNIFF_LEN);
    (&mut *file)
        .take(mime::SNIFF_LEN as u64)
        .read_to_end(&mut head)
        .await?;
    Ok(head)
}

fn header_value(text: &str) -> io::Result<HeaderValue> {
    HeaderValue::from_str(text).map_err(io::Error::other)
}
