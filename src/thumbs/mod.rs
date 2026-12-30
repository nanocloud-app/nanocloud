//! Thumbnails of photos for the grid view.
//!
//! Nothing is stored on the server: a thumbnail is made when a browser asks
//! for it and only that browser keeps it. The URL carries the file's size
//! and modification time, so a changed file gets a new URL.
//!
//! Untrusted images are decoded in a helper process (the same binary, run as
//! `nanocloud thumbnail-worker`), never in the server. Release builds abort
//! on a panic, and a broken or hostile file can also make a decoder loop or
//! run out of memory; a process can be killed and started again. It also
//! runs at the lowest priority, so thumbnails do not slow down downloads or
//! streaming, and it exits when nobody is browsing.
//!
//! The server reads the file and sends its bytes to the helper, which never
//! sees a path and opens no files. One thumbnail is made at a time. Waiting
//! requests are served newest first: after scrolling, the newest ones are
//! for what is on screen.
//!
//! * [`Thumbnailer`]: the server's side, which queues requests and looks
//!   after the helper;
//! * [`render`]: image bytes → thumbnail;
//! * [`protocol`]: the messages between server and helper;
//! * [`worker`]: the helper process.

mod helper;
pub mod protocol;
mod queue;
pub mod render;
mod thumbnailer;
pub mod worker;

pub use queue::{Key, Outcome};
pub use thumbnailer::{Status, Thumbnailer, ThumbnailerConfig};

use std::time::Duration;

/// Width and height of a thumbnail in pixels. Grid tiles are up to 260 CSS
/// pixels wide; 384 covers them on most high-density screens. Smaller images
/// keep their size.
pub const EDGE: u32 = 384;

/// Part of a thumbnail's URL, next to the file's size and time. Raise it when
/// the output changes (size, cut, quality), or browsers keep showing the old
/// thumbnails they cached. The frontend has the same number.
pub const REVISION: u32 = 1;

/// Quality of JPEG thumbnails, which are typically 10–30 KB.
pub const JPEG_QUALITY: u8 = 80;

/// Largest image file that is read into memory and sent to the helper.
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

/// CPU time one image may cost the helper before it counts as stuck.
pub const JOB_CPU_BUDGET: Duration = Duration::from_secs(30);

/// Longest a request waits for its thumbnail. It waits silently, so this must
/// stay below the time after which the server closes an idle connection.
pub const MAX_WAIT: Duration = Duration::from_secs(60);

/// Largest encoded thumbnail. A square of [`EDGE`] pixels stays well below
/// this even as an uncompressed PNG, so anything larger is a bug.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

#[cfg(test)]
mod tests {
    #[test]
    fn frontend_and_server_thumbnail_revisions_match() {
        let constants = include_str!("../../web/assets/js/constants.js");
        let line = format!("export const THUMBNAIL_REVISION = {};", super::REVISION);
        assert!(constants.contains(&line));
    }
}
