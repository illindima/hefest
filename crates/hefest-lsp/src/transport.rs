//! LSP framing: `Content-Length: N\r\n\r\n` then N bytes of JSON.

use std::io::{self, BufRead, Read, Write};

use serde_json::Value;

/// The largest message accepted (a server gone wrong must not exhaust memory).
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// The longest line of a header, or of what a server logs, that is kept.
const MAX_LINE: u64 = 64 * 1024;

/// Reads a line, or the first part of one that is too long. `Ok(None)` at the end.
pub fn read_line(r: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = Vec::new();
    let n = r.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
    Ok((n > 0).then(|| String::from_utf8_lossy(&line).into_owned()))
}

/// Reads one message. `Ok(None)` at a clean end of stream.
pub fn read_message(r: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length: Option<usize> = None;
    loop {
        let Some(line) = read_line(r)? else {
            return if length.is_none() {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        };
        if line.len() as u64 == MAX_LINE {
            let why = "a header without an end";
            return Err(io::Error::new(io::ErrorKind::InvalidData, why));
        }
        let header = line.trim_end();
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok();
        }
    }
    let n = length.unwrap_or(0);
    if n > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message of {n} bytes"),
        ));
    }
    let mut body = vec![0; n];
    r.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn write_message(w: &mut impl Write, msg: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(io::Error::other)?;
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trips_and_skips_other_headers() {
        let mut buf = Vec::new();
        write_message(
            &mut buf,
            &json!({"jsonrpc": "2.0", "method": "a", "params": "ü"}),
        )
        .unwrap();
        let mut extra = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n".to_vec();
        extra.extend_from_slice(&buf);
        buf.extend_from_slice(&extra);
        let mut r = io::Cursor::new(buf);
        for _ in 0..2 {
            let m = read_message(&mut r).unwrap().unwrap();
            assert_eq!(m["params"], "ü");
        }
        assert!(read_message(&mut r).unwrap().is_none());
    }

    #[test]
    fn truncated_or_bad_messages_are_errors() {
        let mut r = io::Cursor::new(b"Content-Length: 10\r\n\r\n{}".to_vec());
        assert!(read_message(&mut r).is_err());
        let mut r = io::Cursor::new(b"Content-Length: 2\r\n\r\n{x".to_vec());
        assert!(read_message(&mut r).is_err());
    }

    #[test]
    fn a_line_without_an_end_is_not_kept() {
        let mut r = io::BufReader::new(io::repeat(b'x'));
        assert!(read_message(&mut r).is_err());
        assert_eq!(read_line(&mut r).unwrap().unwrap().len() as u64, MAX_LINE);
    }
}
