//! The messages between the server and the thumbnail helper, over the
//! helper's stdin and stdout. Integers are little-endian.
//!
//! * The helper starts with a **hello**: `NCTW`, the protocol version
//!   (`u16`) and the program version (`u8` length + text). The server checks
//!   both: after an update, the file it starts may be a newer release than
//!   the running server.
//! * **Request**: operation (`u8`, 1 = thumbnail), job number (`u32`),
//!   length (`u32`), then the image file.
//! * **Response**: job number (`u32`), status (`u8`), length (`u32`), then
//!   the thumbnail (status 0 = JPEG, 1 = PNG) or why there is none (2 =
//!   unsupported, 3 = too large, 4 = invalid, with the decoder's words).
//!
//! The two sides cannot deadlock on a full pipe: the helper reads a whole
//! request before it writes anything, and the server writes a whole request
//! before it reads. Keep it that way.
//!
//! The server's side is asynchronous; the helper's is not, it has no
//! runtime. Both check lengths before they allocate anything.

use std::io::{self, Read, Write};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{
    MAX_OUTPUT_BYTES, MAX_SOURCE_BYTES,
    render::{Kind, RenderError, Thumb},
};
use crate::version;

/// Raise when the messages change.
pub const PROTOCOL: u16 = 1;

const MAGIC: [u8; 4] = *b"NCTW";
const OP_THUMBNAIL: u8 = 1;

const STATUS_JPEG: u8 = 0;
const STATUS_PNG: u8 = 1;
const STATUS_UNSUPPORTED: u8 = 2;
const STATUS_TOO_LARGE: u8 = 3;
const STATUS_INVALID: u8 = 4;

/// Longest reason sent for an invalid image; it is only logged.
const MAX_REASON_BYTES: usize = 1024;

/// The helper's first message.
#[derive(Debug, PartialEq, Eq)]
pub struct Hello {
    pub protocol: u16,
    pub version: String,
}

/// The helper's answer to one request.
#[derive(Debug)]
pub struct Response {
    pub id: u32,
    pub result: Result<Thumb, RenderError>,
}

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

// ── The helper's side ────────────────────────────────────────────────

pub fn write_hello(output: &mut impl Write) -> io::Result<()> {
    let version = version::VERSION.as_bytes();
    let length = u8::try_from(version.len()).map_err(|_| corrupt("version too long"))?;
    output.write_all(&MAGIC)?;
    output.write_all(&PROTOCOL.to_le_bytes())?;
    output.write_all(&[length])?;
    output.write_all(version)
}

/// The next request (job number and image file), or `None` when the input
/// ends between two requests: the server closed the pipe.
pub fn read_request(input: &mut impl Read) -> io::Result<Option<(u32, Vec<u8>)>> {
    let mut operation = [0; 1];
    match input.read_exact(&mut operation) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    if operation[0] != OP_THUMBNAIL {
        return Err(corrupt("unknown operation"));
    }
    let mut number = [0; 4];
    input.read_exact(&mut number)?;
    let id = u32::from_le_bytes(number);
    input.read_exact(&mut number)?;
    let length = u32::from_le_bytes(number);
    if u64::from(length) > MAX_SOURCE_BYTES {
        return Err(corrupt("request too large"));
    }
    let mut data = vec![0; length as usize];
    input.read_exact(&mut data)?;
    Ok(Some((id, data)))
}

pub fn write_response(
    output: &mut impl Write,
    id: u32,
    result: &Result<Thumb, RenderError>,
) -> io::Result<()> {
    let (status, payload): (u8, &[u8]) = match result {
        Ok(thumb) => match thumb.kind {
            Kind::Jpeg => (STATUS_JPEG, &thumb.data),
            Kind::Png => (STATUS_PNG, &thumb.data),
        },
        Err(RenderError::Unsupported) => (STATUS_UNSUPPORTED, &[]),
        Err(RenderError::TooLarge) => (STATUS_TOO_LARGE, &[]),
        Err(RenderError::Invalid(reason)) => {
            let end = reason.floor_char_boundary(MAX_REASON_BYTES);
            (STATUS_INVALID, &reason.as_bytes()[..end])
        }
    };
    let length = u32::try_from(payload.len()).map_err(|_| corrupt("response too large"))?;
    output.write_all(&id.to_le_bytes())?;
    output.write_all(&[status])?;
    output.write_all(&length.to_le_bytes())?;
    output.write_all(payload)
}

// ── The server's side ────────────────────────────────────────────────

pub async fn read_hello(input: &mut (impl AsyncRead + Unpin)) -> io::Result<Hello> {
    let mut magic = [0; 4];
    input.read_exact(&mut magic).await?;
    if magic != MAGIC {
        return Err(corrupt("not a thumbnail helper"));
    }
    let protocol = input.read_u16_le().await?;
    let mut version = vec![0; usize::from(input.read_u8().await?)];
    input.read_exact(&mut version).await?;
    Ok(Hello {
        protocol,
        version: String::from_utf8_lossy(&version).into_owned(),
    })
}

pub async fn write_request(
    output: &mut (impl AsyncWrite + Unpin),
    id: u32,
    data: &[u8],
) -> io::Result<()> {
    let length = u32::try_from(data.len()).map_err(|_| corrupt("request too large"))?;
    output.write_u8(OP_THUMBNAIL).await?;
    output.write_u32_le(id).await?;
    output.write_u32_le(length).await?;
    output.write_all(data).await?;
    output.flush().await
}

pub async fn read_response(input: &mut (impl AsyncRead + Unpin)) -> io::Result<Response> {
    let id = input.read_u32_le().await?;
    let status = input.read_u8().await?;
    let length = input.read_u32_le().await? as usize;
    let limit = match status {
        STATUS_JPEG | STATUS_PNG => MAX_OUTPUT_BYTES,
        _ => MAX_REASON_BYTES,
    };
    if length > limit {
        return Err(corrupt("response too large"));
    }
    let mut data = vec![0; length];
    input.read_exact(&mut data).await?;
    let result = match status {
        STATUS_JPEG => Ok(Thumb {
            kind: Kind::Jpeg,
            data,
        }),
        STATUS_PNG => Ok(Thumb {
            kind: Kind::Png,
            data,
        }),
        STATUS_UNSUPPORTED => Err(RenderError::Unsupported),
        STATUS_TOO_LARGE => Err(RenderError::TooLarge),
        STATUS_INVALID => Err(RenderError::Invalid(
            String::from_utf8_lossy(&data).into_owned(),
        )),
        _ => return Err(corrupt("unknown status")),
    };
    Ok(Response { id, result })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn answer(result: Result<Thumb, RenderError>) -> Response {
        let mut bytes = Vec::new();
        write_response(&mut bytes, 7, &result).unwrap();
        let mut input = &bytes[..];
        let response = read_response(&mut input).await.unwrap();
        assert!(input.is_empty());
        response
    }

    #[tokio::test]
    async fn helper_hello_message_round_trips() {
        let mut bytes = Vec::new();
        write_hello(&mut bytes).unwrap();
        let hello = read_hello(&mut &bytes[..]).await.unwrap();
        assert_eq!(
            hello,
            Hello {
                protocol: PROTOCOL,
                version: version::VERSION.to_string(),
            }
        );
    }

    #[tokio::test]
    async fn requests_round_trip_and_end_of_input_is_detected() {
        let mut bytes = Vec::new();
        write_request(&mut bytes, 7, b"image").await.unwrap();
        write_request(&mut bytes, 8, b"").await.unwrap();
        let mut input = &bytes[..];
        assert_eq!(
            read_request(&mut input).unwrap(),
            Some((7, b"image".to_vec()))
        );
        assert_eq!(read_request(&mut input).unwrap(), Some((8, Vec::new())));
        assert_eq!(read_request(&mut input).unwrap(), None);
    }

    #[tokio::test]
    async fn helper_responses_round_trip() {
        for kind in [Kind::Jpeg, Kind::Png] {
            let response = answer(Ok(Thumb {
                kind,
                data: vec![1, 2, 3],
            }))
            .await;
            assert_eq!(response.id, 7);
            let thumb = response.result.unwrap();
            assert_eq!((thumb.kind, thumb.data), (kind, vec![1, 2, 3]));
        }
        assert!(matches!(
            answer(Err(RenderError::Unsupported)).await.result,
            Err(RenderError::Unsupported)
        ));
        assert!(matches!(
            answer(Err(RenderError::TooLarge)).await.result,
            Err(RenderError::TooLarge)
        ));
        assert!(matches!(
            answer(Err(RenderError::Invalid("bad marker".into()))).await.result,
            Err(RenderError::Invalid(reason)) if reason == "bad marker"
        ));
    }

    #[tokio::test]
    async fn long_error_reasons_are_cut_on_a_character_boundary() {
        let response = answer(Err(RenderError::Invalid("é".repeat(MAX_REASON_BYTES)))).await;
        let Err(RenderError::Invalid(reason)) = response.result else {
            panic!("expected an invalid image");
        };
        assert_eq!(reason, "é".repeat(MAX_REASON_BYTES / 2));
    }

    #[tokio::test]
    async fn truncated_messages_are_errors() {
        let mut request = Vec::new();
        write_request(&mut request, 7, b"image").await.unwrap();
        let error = read_request(&mut &request[..request.len() - 1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);

        let mut response = Vec::new();
        write_response(&mut response, 7, &Err(RenderError::Invalid("x".into()))).unwrap();
        let error = read_response(&mut &response[..response.len() - 1])
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn oversized_messages_are_refused() {
        let mut request = vec![OP_THUMBNAIL, 0, 0, 0, 0];
        request.extend(u32::MAX.to_le_bytes());
        let error = read_request(&mut &request[..]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        for (status, limit) in [
            (STATUS_JPEG, MAX_OUTPUT_BYTES),
            (STATUS_INVALID, MAX_REASON_BYTES),
        ] {
            let mut response = vec![0, 0, 0, 0, status];
            response.extend((limit as u32 + 1).to_le_bytes());
            let error = read_response(&mut &response[..]).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[tokio::test]
    async fn input_without_the_protocol_magic_is_refused() {
        let error = read_hello(&mut &b"HTTP/1.1 200 OK"[..]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
