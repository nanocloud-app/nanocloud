//! Wall-clock helpers.
//!
//! Every timestamp NanoCloud stores is a unix time in whole seconds (UTC).
//! Formatting lives here so all output looks the same.

use std::time::{SystemTime, UNIX_EPOCH};

use time::{OffsetDateTime, format_description::BorrowedFormatItem, macros::format_description};

/// `2026-12-07 10:15:00 UTC` — for people.
const HUMAN: &[BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day] [hour]:[minute]:[second] UTC");

/// `20261207T101500Z` — for file names; sorts chronologically as text.
const COMPACT: &[BorrowedFormatItem<'_>] =
    format_description!("[year][month][day]T[hour][minute][second]Z");

/// Current unix time in seconds.
pub fn now_unix() -> i64 {
    // A clock before 1970 only happens on a badly misconfigured machine;
    // treat it as the epoch rather than failing.
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX))
}

/// Formats a unix timestamp for display, e.g. `2026-12-07 10:15:00 UTC`.
pub fn format_human(unix: i64) -> String {
    format(unix, HUMAN)
}

/// Formats a unix timestamp for use in file names, e.g. `20261207T101500Z`.
pub fn format_compact(unix: i64) -> String {
    format(unix, COMPACT)
}

fn format(unix: i64, description: &[BorrowedFormatItem<'_>]) -> String {
    OffsetDateTime::from_unix_timestamp(unix)
        .ok()
        .and_then(|dt| dt.format(description).ok())
        // Out-of-range values cannot be rendered as a date; show the raw number.
        .unwrap_or_else(|| unix.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_formatted_in_utc() {
        // 2026-12-07 10:15:00 UTC
        let ts = 1_796_638_500;
        assert_eq!(format_human(ts), "2026-12-07 10:15:00 UTC");
        assert_eq!(format_compact(ts), "20261207T101500Z");
    }

    #[test]
    fn unrepresentable_timestamps_are_shown_as_numbers() {
        assert_eq!(format_human(i64::MAX), i64::MAX.to_string());
    }
}
