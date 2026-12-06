//! `Content-Length` framing of JSON-RPC messages.

use serde_json::Value;
use std::io::{self, BufRead, Write};

/// Upper bound for one message; anything larger is treated as a broken stream.
const MAX_MESSAGE: usize = 64 << 20;

/// Reads one message. `Ok(None)` means the stream ended cleanly.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if length.is_some() {
                break;
            }
            continue; // tolerate stray blank lines between messages
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.filter(|&n| n <= MAX_MESSAGE).ok_or_else(|| io::Error::other("bad Content-Length"))?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(io::Error::other)
}

pub fn write_message(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_and_header_tolerance() {
        let mut buf = Vec::new();
        write_message(&mut buf, &json!({"jsonrpc": "2.0", "id": 1, "method": "x", "params": {"s": "é🔥"}})).unwrap();
        write_message(&mut buf, &json!({"jsonrpc": "2.0", "method": "y"})).unwrap();
        // A server may send an extra Content-Type header and lower-case names.
        buf.extend_from_slice(b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc\r\n\r\n{}");
        let mut r = std::io::BufReader::new(&buf[..]);
        assert_eq!(read_message(&mut r).unwrap().unwrap()["params"]["s"], "é🔥");
        assert_eq!(read_message(&mut r).unwrap().unwrap()["method"], "y");
        assert_eq!(read_message(&mut r).unwrap().unwrap(), json!({}));
        assert!(read_message(&mut r).unwrap().is_none());
    }

    #[test]
    fn rejects_missing_length() {
        let mut r = std::io::BufReader::new(&b"X-Foo: 1\r\n\r\n{}"[..]);
        // No Content-Length: the header block never completes, then EOF.
        assert!(read_message(&mut r).unwrap().is_none());
    }
}
