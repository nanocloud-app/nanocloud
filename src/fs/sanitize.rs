//! Rules for file and folder names.
//!
//! Two levels of strictness:
//!
//! * **New names** (create folder, rename, upload) must be portable: valid
//!   on Linux, macOS *and* Windows, so the storage can be copied to any disk
//!   or served over SMB without surprises. See [`check_new_name`].
//! * **Existing names** (anything already on disk, possibly created over
//!   SSH or SMB) only have to be *safe* to address. They may contain
//!   characters that new names may not, and must stay reachable. See
//!   [`is_safe_segment`].

/// Longest name most filesystems accept (ext4, NTFS, APFS: 255).
pub const MAX_NAME_BYTES: usize = 255;

/// Characters Windows does not allow in names (besides control characters).
const WINDOWS_FORBIDDEN: &[char] = &['<', '>', ':', '"', '|', '?', '*'];

/// Why a new name was refused. The messages are shown to users.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("The name is empty.")]
    Empty,
    #[error("\".\" and \"..\" are not allowed as names.")]
    Dots,
    #[error("The name is too long (at most {MAX_NAME_BYTES} bytes).")]
    TooLong,
    #[error("Names cannot contain \"/\" or \"\\\".")]
    Separator,
    #[error("Names cannot contain control characters.")]
    ControlCharacter,
    #[error("Names cannot contain any of < > : \" | ? *")]
    ForbiddenCharacter,
    #[error("Names cannot end with a dot or a space.")]
    TrailingDotOrSpace,
    #[error("Names cannot start or end with a space.")]
    SurroundingSpace,
    #[error("\"{0}\" is a reserved name on Windows.")]
    ReservedOnWindows(String),
}

/// Checks a name for a new file or folder (see the module docs).
pub fn check_new_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name == "." || name == ".." {
        return Err(NameError::Dots);
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if name.contains(['/', '\\']) {
        return Err(NameError::Separator);
    }
    if name.chars().any(char::is_control) {
        return Err(NameError::ControlCharacter);
    }
    if name.contains(WINDOWS_FORBIDDEN) {
        return Err(NameError::ForbiddenCharacter);
    }
    if name.starts_with(' ') || name.ends_with(' ') {
        return Err(NameError::SurroundingSpace);
    }
    if name.ends_with('.') {
        return Err(NameError::TrailingDotOrSpace);
    }
    if is_reserved_on_windows(name) {
        return Err(NameError::ReservedOnWindows(name.to_owned()));
    }
    Ok(())
}

/// Turns any name (e.g. one sent by a browser from another OS) into an
/// acceptable new name, replacing what is not allowed. Never fails.
pub fn sanitize(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if c.is_control() || c == '/' || c == '\\' || WINDOWS_FORBIDDEN.contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut clean = replaced.trim_matches(' ').trim_end_matches('.').to_owned();
    truncate_to_bytes(&mut clean, MAX_NAME_BYTES);
    // Truncation may expose a new trailing dot or space.
    let trimmed_len = clean.trim_end_matches(['.', ' ']).len();
    clean.truncate(trimmed_len);

    if clean.is_empty() {
        return "unnamed".to_owned();
    }
    if is_reserved_on_windows(&clean) {
        clean.insert(0, '_');
    }
    clean
}

/// Whether a segment of a path to an *existing* item is safe to use.
///
/// Rejects only what could escape or confuse path handling: empty, `.`,
/// `..`, NUL, and on Windows the characters that would change the meaning
/// of a path (separators, drive letters and alternate data streams).
pub fn is_safe_segment(segment: &str) -> bool {
    if segment.is_empty() || segment == "." || segment == ".." || segment.contains('\0') {
        return false;
    }
    if cfg!(windows) && (segment.contains(['\\', ':']) || is_reserved_on_windows(segment)) {
        return false;
    }
    true
}

/// Names starting with a dot are hidden (Unix convention, as in v3).
pub fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.')
}

/// Windows device names (`CON`, `NUL`, `COM1`, ...), which are reserved with
/// or without an extension and in any case (`nul.txt` too).
fn is_reserved_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        _ => {
            let digits = upper
                .strip_prefix("COM")
                .or_else(|| upper.strip_prefix("LPT"));
            matches!(digits, Some(d) if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() && d != "0")
        }
    }
}

/// Shortens `text` to at most `max` bytes without splitting a character.
fn truncate_to_bytes(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_names() {
        for good in [
            "photo.jpg",
            "Ñandú (2024) [final]+.png",
            "日本語",
            ".env",
            "a b",
            "console.txt",
            "com0",
            "lpt10",
        ] {
            assert_eq!(check_new_name(good), Ok(()), "{good}");
        }
        let cases = [
            ("", NameError::Empty),
            ("..", NameError::Dots),
            ("a/b", NameError::Separator),
            ("a\\b", NameError::Separator),
            ("a\0b", NameError::ControlCharacter),
            ("tab\there", NameError::ControlCharacter),
            ("what?", NameError::ForbiddenCharacter),
            ("c:", NameError::ForbiddenCharacter),
            (" lead", NameError::SurroundingSpace),
            ("trail ", NameError::SurroundingSpace),
            ("dot.", NameError::TrailingDotOrSpace),
            ("NUL", NameError::ReservedOnWindows("NUL".into())),
            ("com1.txt", NameError::ReservedOnWindows("com1.txt".into())),
        ];
        for (name, expected) in cases {
            assert_eq!(check_new_name(name), Err(expected), "{name:?}");
        }
        assert_eq!(check_new_name(&"x".repeat(256)), Err(NameError::TooLong));
        assert_eq!(check_new_name("com0"), Ok(()));
        assert_eq!(check_new_name("console"), Ok(()));
    }

    #[test]
    fn sanitizing_always_yields_a_valid_name() {
        let cases = [
            ("report: draft?.docx", "report_ draft_.docx"),
            ("../../etc/passwd", ".._.._etc_passwd"),
            ("  spaced.  ", "spaced"),
            ("", "unnamed"),
            ("...", "unnamed"),
            ("aux.log", "_aux.log"),
            ("ok.txt", "ok.txt"),
        ];
        for (input, expected) in cases {
            assert_eq!(sanitize(input), expected, "{input:?}");
            assert_eq!(check_new_name(&sanitize(input)), Ok(()), "{input:?}");
        }
        // Multi-byte characters are never split when truncating.
        let long = "é".repeat(200);
        let clean = sanitize(&long);
        assert!(clean.len() <= MAX_NAME_BYTES);
        assert_eq!(check_new_name(&clean), Ok(()));
    }

    #[test]
    fn existing_segments_are_lenient_but_safe() {
        assert!(is_safe_segment("what?"));
        assert!(is_safe_segment(".hidden"));
        assert!(!is_safe_segment(".."));
        assert!(!is_safe_segment("."));
        assert!(!is_safe_segment(""));
        assert!(!is_safe_segment("a\0"));
        assert_eq!(is_safe_segment("a:b"), !cfg!(windows));
    }
}
