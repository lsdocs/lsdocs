//! `file:` URIs and the paths they name.

use std::path::{Path, PathBuf};

/// The path a `file:` URI names, normalized ([`normalize`]); `None` for
/// other schemes and hosts.
pub fn to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let decoded = decode(rest)?;
    // `/C:/x` is `C:/x`.
    let bytes = decoded.as_bytes();
    let path = if bytes.len() >= 3 && bytes[2] == b':' && bytes[1].is_ascii_alphabetic() {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    Some(normalize(Path::new(path)))
}

/// The `file:` URI of an absolute `path`.
pub fn from_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = if text.starts_with('/') {
        text
    } else {
        format!("/{text}")
    };
    let mut uri = String::from("file://");
    for &b in text.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

/// `path` in one spelling, so paths from URIs and from the host compare
/// equal: the platform's separators and, on Windows, an upper-case drive
/// letter and no `\\?\` prefix.
pub fn normalize(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        let text = text
            .strip_prefix(r"\\?\")
            .unwrap_or(&text)
            .replace('/', "\\");
        let mut chars: Vec<char> = text.chars().collect();
        if chars.len() >= 2 && chars[1] == ':' {
            chars[0] = chars[0].to_ascii_uppercase();
        }
        PathBuf::from(chars.into_iter().collect::<String>())
    } else {
        path.to_path_buf()
    }
}

fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn round_trips() {
        let path = if cfg!(windows) {
            PathBuf::from(r"C:\dev\my docs\a#1.rst")
        } else {
            PathBuf::from("/dev/my docs/a#1.rst")
        };
        let uri = from_path(&path);
        assert!(uri.contains("my%20docs/a%231.rst"), "{uri}");
        assert_eq!(to_path(&uri).unwrap(), path);
        assert_eq!(to_path("untitled:Untitled-1"), None);
    }

    #[cfg(windows)]
    #[test]
    fn vs_code_spelling() {
        assert_eq!(
            to_path("file:///c%3A/dev/a.rst").unwrap(),
            PathBuf::from(r"C:\dev\a.rst")
        );
    }
}
