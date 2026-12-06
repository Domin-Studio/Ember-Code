//! `file://` URIs ↔ paths (percent-encoding per RFC 3986).

use lsp_types::Uri;
use std::path::{Path, PathBuf};
use std::str::FromStr;

fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b':')
}

pub fn path_to_uri(path: &Path) -> Uri {
    let s = path.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("//?/").unwrap_or(&s);
    let mut out = String::from("file://");
    if !s.starts_with('/') {
        out.push('/'); // Windows drive paths: file:///C:/…
    }
    for b in s.bytes() {
        if keep(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Uri::from_str(&out).expect("percent-encoded file URI is valid")
}

pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let s = uri.as_str();
    let rest = s.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    // "/C:/x" → "C:/x" on Windows.
    let path = match path.as_bytes() {
        [b'/', d, b':', ..] if d.is_ascii_alphabetic() => &path[1..],
        _ => &path,
    };
    Some(PathBuf::from(if cfg!(windows) { path.replace('/', "\\") } else { path.to_string() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_spaces_and_unicode() {
        let p = if cfg!(windows) {
            PathBuf::from(r"D:\Ember Code\src\zażółć.rs")
        } else {
            PathBuf::from("/home/u/Ember Code/zażółć.rs")
        };
        let uri = path_to_uri(&p);
        assert!(uri.as_str().starts_with("file:///"));
        assert!(uri.as_str().contains("Ember%20Code"), "{}", uri.as_str());
        assert_eq!(uri_to_path(&uri).unwrap(), p);
    }

    #[test]
    fn decodes_lowercase_escapes_and_encoded_colons() {
        let uri = Uri::from_str("file:///c%3a/a%20b/x.rs").unwrap();
        let p = uri_to_path(&uri).unwrap();
        assert!(p.to_string_lossy().ends_with("x.rs"));
        assert!(p.to_string_lossy().contains("a b"));
    }
}
