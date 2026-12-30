//! SHA-256 and hex helpers shared across modules (migration checksums,
//! frontend build ID, token hashing, download and backup checksums).

use std::io::{self, Read, Write};

use sha2::{Digest, Sha256};

/// SHA-256 digest of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Copies `reader` to `writer` and returns the number of bytes copied and
/// their SHA-256 digest. Pass [`io::sink`] to only hash.
pub fn copy_sha256(mut reader: impl Read, mut writer: impl Write) -> io::Result<(u64, [u8; 32])> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut total = 0;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                hasher.update(&buffer[..read]);
                writer.write_all(&buffer[..read])?;
                total += read as u64;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok((total, hasher.finalize().into()))
}

/// SHA-256 digest of `data` as lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    to_hex(&sha256(data))
}

/// Lowercase hex encoding.
pub fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            // Writing to a String cannot fail.
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// Decodes exactly `N` bytes from hex (either case). `None` if `text` is not
/// `2 * N` hex digits.
pub fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    // Checked up front: `from_str_radix` would also accept a leading `+`.
    if text.len() != 2 * N || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; N];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
        let digit = |b: u8| (b as char).to_digit(16).expect("checked above") as u8;
        *byte = digit(pair[0]) << 4 | digit(pair[1]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_a_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(to_hex(&[0x00, 0x0f, 0xff]), "000fff");
    }

    #[test]
    fn copying_returns_the_size_and_hash() {
        let mut out = Vec::new();
        let (size, digest) = copy_sha256(&b"abc"[..], &mut out).unwrap();
        assert_eq!((size, out.as_slice()), (3, &b"abc"[..]));
        assert_eq!(digest, sha256(b"abc"));
    }

    #[test]
    fn hex_parses_back_and_rejects_bad_input() {
        assert_eq!(from_hex::<3>("000fFF"), Some([0x00, 0x0f, 0xff]));
        assert_eq!(from_hex::<3>(&to_hex(&[1, 2, 3])), Some([1, 2, 3]));
        for bad in ["", "000f", "000fff00", "00 fff", "+0ffff", "ééé"] {
            assert_eq!(from_hex::<3>(bad), None, "{bad:?}");
        }
    }
}
