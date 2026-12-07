//! The `Range` request header (RFC 9110 §14), for single byte ranges.
//!
//! Browsers and media players only ever ask for one range at a time (to
//! seek, or to resume a download). A request for several ranges at once is
//! answered with the whole file, which RFC 9110 allows, so multipart
//! responses are never needed.
//!
//! Fixes v3 defect #2: the end of a range is clamped to the file size, and
//! suffix ranges (`bytes=-500`, the last 500 bytes) are supported.

/// An inclusive byte range that lies inside the file: `start <= end < size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    /// Number of bytes in the range (never zero).
    pub fn byte_count(&self) -> u64 {
        self.end - self.start + 1
    }
}

/// What a `Range` header asks for, measured against the file's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeRequest {
    /// No usable range: send the whole file (`200`). This includes headers
    /// that are malformed, use another unit, or ask for several ranges, all
    /// of which RFC 9110 says to ignore.
    Full,
    /// Send this part of the file (`206`).
    Partial(ByteRange),
    /// A well-formed range that lies entirely beyond the end of the file
    /// (`416`).
    Unsatisfiable,
}

/// Interprets a `Range` header value for a file of `size` bytes.
///
/// | Header            | size 1000          |
/// |-------------------|--------------------|
/// | `bytes=0-499`     | bytes 0–499        |
/// | `bytes=500-`      | bytes 500–999      |
/// | `bytes=-200`      | bytes 800–999      |
/// | `bytes=900-5000`  | bytes 900–999      |
/// | `bytes=1000-`     | unsatisfiable      |
/// | `bytes=0-1,5-6`   | whole file         |
pub fn parse(header: &str, size: u64) -> RangeRequest {
    let Some(spec) = strip_unit(header) else {
        return RangeRequest::Full;
    };
    if spec.contains(',') {
        return RangeRequest::Full;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return RangeRequest::Full;
    };
    let (first, last) = (first.trim(), last.trim());

    if first.is_empty() {
        // `-n`: the last n bytes.
        let Some(suffix) = number(last) else {
            return RangeRequest::Full;
        };
        if suffix == 0 || size == 0 {
            return RangeRequest::Unsatisfiable;
        }
        let start = size.saturating_sub(suffix);
        return RangeRequest::Partial(ByteRange {
            start,
            end: size - 1,
        });
    }

    let Some(start) = number(first) else {
        return RangeRequest::Full;
    };
    let end = if last.is_empty() {
        None
    } else {
        match number(last) {
            Some(end) if end >= start => Some(end),
            // `5-2` or garbage: not a valid range, so it is ignored.
            _ => return RangeRequest::Full,
        }
    };
    if start >= size {
        return RangeRequest::Unsatisfiable;
    }
    RangeRequest::Partial(ByteRange {
        start,
        end: end.map_or(size - 1, |end| end.min(size - 1)),
    })
}

/// The range set after `bytes=` (the unit is case-insensitive).
fn strip_unit(header: &str) -> Option<&str> {
    let (unit, spec) = header.trim().split_once('=')?;
    unit.trim().eq_ignore_ascii_case("bytes").then_some(spec)
}

/// A non-negative decimal number. Signs and other characters are refused;
/// a value too large for `u64` is treated as the largest one (it only ever
/// means "to the end").
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.parse().unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partial(start: u64, end: u64) -> RangeRequest {
        RangeRequest::Partial(ByteRange { start, end })
    }

    #[test]
    fn range_table() {
        use RangeRequest::{Full, Unsatisfiable};
        let size = 1000;
        let cases = [
            // Ordinary ranges.
            ("bytes=0-499", partial(0, 499)),
            ("bytes=500-999", partial(500, 999)),
            ("bytes=0-0", partial(0, 0)),
            ("bytes=999-999", partial(999, 999)),
            // Open-ended (what video players send to seek).
            ("bytes=0-", partial(0, 999)),
            ("bytes=500-", partial(500, 999)),
            // Suffix ranges: the last n bytes (v3 ignored these).
            ("bytes=-200", partial(800, 999)),
            ("bytes=-1", partial(999, 999)),
            ("bytes=-5000", partial(0, 999)),
            // An end past the file is clamped (v3 sent a wrong length).
            ("bytes=0-999999999", partial(0, 999)),
            ("bytes=900-5000", partial(900, 999)),
            ("bytes=0-99999999999999999999999", partial(0, 999)),
            // Spelling variations.
            ("BYTES=1-2", partial(1, 2)),
            (" bytes = 1 - 2 ", partial(1, 2)),
            // Nothing of the file can be sent.
            ("bytes=1000-", Unsatisfiable),
            ("bytes=1000-2000", Unsatisfiable),
            ("bytes=-0", Unsatisfiable),
            // Invalid or unsupported: ignored, the whole file is sent.
            ("bytes=500-100", Full),
            ("bytes=0-1,5-6", Full),
            ("bytes=abc", Full),
            ("bytes=-", Full),
            ("bytes=+1-2", Full),
            ("bytes=1--2", Full),
            ("items=0-10", Full),
            ("0-10", Full),
            ("", Full),
        ];
        for (header, expected) in cases {
            assert_eq!(parse(header, size), expected, "{header:?}");
        }
    }

    #[test]
    fn empty_files_have_no_satisfiable_range() {
        assert_eq!(parse("bytes=0-", 0), RangeRequest::Unsatisfiable);
        assert_eq!(parse("bytes=-10", 0), RangeRequest::Unsatisfiable);
        assert_eq!(parse("bytes=0-0", 0), RangeRequest::Unsatisfiable);
    }

    #[test]
    fn byte_count_is_inclusive() {
        assert_eq!(ByteRange { start: 0, end: 0 }.byte_count(), 1);
        assert_eq!(ByteRange { start: 10, end: 19 }.byte_count(), 10);
    }
}
