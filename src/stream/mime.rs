//! Content types and the inline-vs-attachment policy for stored files.
//!
//! The type comes from the file extension: a small override table (ported
//! from v3, so media players get the types they expect), then
//! `mime_guess`. A file with an unknown extension is sniffed from its first
//! bytes, so a `README` opens as text and a photo without an extension
//! still shows.
//!
//! Anyone with upload rights can store a file, and the files are served
//! from NanoCloud's own origin. A stored HTML, SVG or JavaScript file
//! opened in the browser could run scripts with the visitor's session
//! (stored XSS). So only types that cannot run scripts are ever shown
//! inline. Everything else is downloaded, and `nosniff` stops the browser
//! from second-guessing the type.

use std::path::Path;

/// How the browser should treat a response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Show it in the tab (images, playable media, PDF, plain text).
    Inline,
    /// Save it as a file.
    Attachment,
}

/// Bytes read from the start of a file of unknown type for sniffing.
pub const SNIFF_LEN: usize = 512;

/// Extensions whose type must not be left to `mime_guess`, either because
/// it guesses differently or because players want this exact type.
const OVERRIDES: &[(&str, &str)] = &[
    // Video
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("mov", "video/quicktime"),
    ("mkv", "video/x-matroska"),
    ("3gp", "video/3gpp"),
    ("webm", "video/webm"),
    ("ogv", "video/ogg"),
    ("avi", "video/x-msvideo"),
    ("wmv", "video/x-ms-wmv"),
    ("flv", "video/x-flv"),
    // Audio (`.ogg` is nearly always audio nowadays)
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("flac", "audio/flac"),
    ("aac", "audio/aac"),
    ("m4a", "audio/mp4"),
    ("ogg", "audio/ogg"),
    ("oga", "audio/ogg"),
    ("opus", "audio/opus"),
    ("wma", "audio/x-ms-wma"),
    // Images
    ("ico", "image/x-icon"),
    // Text that browsers would otherwise download instead of showing.
    ("md", "text/plain"),
    ("log", "text/plain"),
];

/// Types that are shown in the browser. None of them can run scripts.
const INLINE_TYPES: &[&str] = &[
    // Images (not SVG: it can contain scripts)
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/bmp",
    "image/x-icon",
    // Video and audio that browsers can play
    "video/mp4",
    "video/webm",
    "video/ogg",
    "video/quicktime",
    "video/x-matroska",
    "video/3gpp",
    "audio/mpeg",
    "audio/wav",
    "audio/flac",
    "audio/aac",
    "audio/mp4",
    "audio/ogg",
    "audio/opus",
    "audio/webm",
    // Documents
    "application/pdf",
    "text/plain",
    "application/json",
];

/// The content type of a file, from its name alone. `None` if the
/// extension is unknown (see [`sniff`]).
pub fn from_name(name: &str) -> Option<&'static str> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    if let Some((_, mime)) = OVERRIDES.iter().find(|(known, _)| *known == ext) {
        return Some(mime);
    }
    mime_guess::from_ext(&ext).first_raw()
}

/// Guesses a content type from the first bytes of a file (up to
/// [`SNIFF_LEN`]). Falls back to `application/octet-stream`.
pub fn sniff(head: &[u8]) -> &'static str {
    const SIGNATURES: &[(&[u8], &str)] = &[
        (b"%PDF-", "application/pdf"),
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"\x1a\x45\xdf\xa3", "video/x-matroska"),
        (b"ID3", "audio/mpeg"),
        (b"OggS", "audio/ogg"),
        (b"fLaC", "audio/flac"),
        (b"PK\x03\x04", "application/zip"),
        (b"\x1f\x8b", "application/gzip"),
    ];
    if let Some((_, mime)) = SIGNATURES.iter().find(|(magic, _)| head.starts_with(magic)) {
        return mime;
    }
    // RIFF containers and ISO media name their format a few bytes in.
    if head.len() >= 12 && head.starts_with(b"RIFF") {
        match &head[8..12] {
            b"WEBP" => return "image/webp",
            b"WAVE" => return "audio/wav",
            _ => {}
        }
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return match &head[8..12] {
            b"M4A " => "audio/mp4",
            b"qt  " => "video/quicktime",
            b"avif" => "image/avif",
            _ => "video/mp4",
        };
    }
    if looks_like_text(head) {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// UTF-8 without NUL bytes. The last character may be cut off by the
/// sniffing window, which is fine.
fn looks_like_text(head: &[u8]) -> bool {
    if head.is_empty() || head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(err) => err.error_len().is_none() && head.len() - err.valid_up_to() < 4,
    }
}

/// Whether a file of this type is shown in the browser or downloaded.
/// `download` (the user asked to save it) always means attachment.
pub fn disposition(mime: &str, download: bool) -> Disposition {
    if !download && INLINE_TYPES.contains(&mime) {
        Disposition::Inline
    } else {
        Disposition::Attachment
    }
}

/// The `Content-Type` header value: text declares UTF-8, which is what
/// nearly all text files are nowadays (browsers would guess Latin-1).
pub fn content_type(mime: &str) -> String {
    if mime.starts_with("text/") {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_owned()
    }
}

/// The `Content-Disposition` header value, with the file name in both an
/// ASCII fallback and the exact UTF-8 form (RFC 6266 / RFC 8187).
///
/// `inline; filename="Holiday _2024_.mp4"; filename*=UTF-8''Holiday%20%222024%22.mp4`
pub fn content_disposition(disposition: Disposition, name: &str) -> String {
    let kind = match disposition {
        Disposition::Inline => "inline",
        Disposition::Attachment => "attachment",
    };
    let fallback: String = name
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' => c,
            _ => '_',
        })
        .collect();
    format!(
        "{kind}; filename=\"{fallback}\"; filename*=UTF-8''{}",
        percent_encode(name)
    )
}

/// RFC 8187 encoding: everything but `attr-char` is percent-encoded.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_come_from_the_extension() {
        let cases = [
            ("movie.MKV", Some("video/x-matroska")),
            ("clip.mp4", Some("video/mp4")),
            ("song.m4a", Some("audio/mp4")),
            ("song.ogg", Some("audio/ogg")),
            ("notes.md", Some("text/plain")),
            ("photo.jpeg", Some("image/jpeg")),
            ("page.html", Some("text/html")),
            ("drawing.svg", Some("image/svg+xml")),
            ("report.pdf", Some("application/pdf")),
            ("archive.tar.gz", Some("application/gzip")),
            ("README", None),
            ("data.unknownext", None),
            (".bashrc", None),
        ];
        for (name, expected) in cases {
            assert_eq!(from_name(name), expected, "{name}");
        }
    }

    #[test]
    fn unknown_types_are_sniffed() {
        assert_eq!(sniff(b"%PDF-1.7\n..."), "application/pdf");
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n\0\0"), "image/png");
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
        assert_eq!(sniff(b"\0\0\0\x20ftypisom\0\0"), "video/mp4");
        assert_eq!(sniff(b"\0\0\0\x20ftypM4A \0\0"), "audio/mp4");
        assert_eq!(sniff("Hello, wörld\n".as_bytes()), "text/plain");
        assert_eq!(sniff(b"bin\0ary"), "application/octet-stream");
        assert_eq!(sniff(b""), "application/octet-stream");
        assert_eq!(sniff(b"\xff\xfe\xfd"), "application/octet-stream");
        // A multi-byte character cut off at the end of the window.
        let cut = &"ab€".as_bytes()[..4];
        assert_eq!(sniff(cut), "text/plain");
    }

    #[test]
    fn active_content_is_never_inline() {
        for mime in [
            "text/html",
            "image/svg+xml",
            "text/javascript",
            "application/javascript",
            "text/css",
            "application/xml",
            "application/xhtml+xml",
            "application/octet-stream",
        ] {
            assert_eq!(disposition(mime, false), Disposition::Attachment, "{mime}");
        }
        for mime in ["image/png", "video/mp4", "application/pdf", "text/plain"] {
            assert_eq!(disposition(mime, false), Disposition::Inline, "{mime}");
            assert_eq!(disposition(mime, true), Disposition::Attachment, "{mime}");
        }
    }

    #[test]
    fn text_declares_utf8() {
        assert_eq!(content_type("text/plain"), "text/plain; charset=utf-8");
        assert_eq!(content_type("video/mp4"), "video/mp4");
    }

    #[test]
    fn file_names_are_encoded() {
        assert_eq!(
            content_disposition(Disposition::Inline, "Holiday \"2024\".mp4"),
            "inline; filename=\"Holiday _2024_.mp4\"; filename*=UTF-8''Holiday%20%222024%22.mp4"
        );
        assert_eq!(
            content_disposition(Disposition::Attachment, "Grüße.txt"),
            "attachment; filename=\"Gr__e.txt\"; filename*=UTF-8''Gr%C3%BC%C3%9Fe.txt"
        );
        // Characters that would break the header never get through.
        let header = content_disposition(Disposition::Attachment, "a\r\nb;c\\d.txt");
        assert!(!header.contains(['\r', '\n']));
        assert!(header.contains("filename=\"a__b;c_d.txt\""));
    }
}
