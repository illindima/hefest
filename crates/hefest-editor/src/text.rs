//! Decoding and encoding file bytes, preserving encoding, BOM and line endings exactly.
//!
//! The rope keeps the original line endings (even mixed ones), so an unmodified document
//! saves back byte-for-byte. New line breaks use the file's dominant ending.

use ropey::Rope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Fallback for files that are not valid UTF-8 (common for legacy Windows files).
    Windows1252,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Windows1252 => "Windows-1252",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
        }
    }

    /// The platform default for new files.
    pub fn native() -> Self {
        if cfg!(windows) {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("binary file (contains NUL bytes)")]
    Binary,
}

#[derive(Debug)]
pub struct Decoded {
    pub rope: Rope,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
}

/// Decodes file bytes. Detects BOMs, UTF-16 without BOM (by NUL-byte pattern), and falls
/// back to Windows-1252 for invalid UTF-8. Refuses binary files.
pub fn decode(bytes: &[u8]) -> Result<Decoded, DecodeError> {
    let (text, encoding): (String, Encoding) =
        if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
            (utf8_or_lossy(rest), Encoding::Utf8Bom)
        } else if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
            (decode_utf16(rest, true), Encoding::Utf16Le)
        } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
            (decode_utf16(rest, false), Encoding::Utf16Be)
        } else if let Some(le) = sniff_utf16(bytes) {
            (
                decode_utf16(bytes, le),
                if le {
                    Encoding::Utf16Le
                } else {
                    Encoding::Utf16Be
                },
            )
        } else {
            let sample = &bytes[..bytes.len().min(8192)];
            if sample.contains(&0) {
                return Err(DecodeError::Binary);
            }
            match std::str::from_utf8(bytes) {
                Ok(s) => (s.to_owned(), Encoding::Utf8),
                Err(_) => {
                    let (cow, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
                    (cow.into_owned(), Encoding::Windows1252)
                }
            }
        };
    let line_ending = detect_line_ending(&text);
    Ok(Decoded {
        rope: Rope::from_str(&text),
        encoding,
        line_ending,
    })
}

fn utf8_or_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16(bytes: &[u8], le: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|c| match le {
        true => u16::from_le_bytes(*c),
        false => u16::from_be_bytes(*c),
    });
    char::decode_utf16(units)
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// UTF-16 without a BOM: mostly-ASCII text has a NUL in every other byte.
/// Returns `Some(true)` for little endian, `Some(false)` for big endian.
fn sniff_utf16(bytes: &[u8]) -> Option<bool> {
    let sample = &bytes[..bytes.len().min(4096) & !1];
    if sample.len() < 4 {
        return None;
    }
    let pairs = sample.len() / 2;
    let even_nul = sample.iter().step_by(2).filter(|b| **b == 0).count();
    let odd_nul = sample
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|b| **b == 0)
        .count();
    if odd_nul * 10 >= pairs * 7 && even_nul * 10 <= pairs {
        Some(true)
    } else if even_nul * 10 >= pairs * 7 && odd_nul * 10 <= pairs {
        Some(false)
    } else {
        None
    }
}

/// The dominant line ending; files without line breaks use the platform default.
pub fn detect_line_ending(text: &str) -> LineEnding {
    let bytes = text.as_bytes();
    let (mut crlf, mut lf) = (0usize, 0usize);
    for (i, b) in bytes.iter().enumerate().take(1 << 20) {
        if *b == b'\n' {
            if i > 0 && bytes[i - 1] == b'\r' {
                crlf += 1;
            } else {
                lf += 1;
            }
        }
    }
    match (crlf, lf) {
        (0, 0) => LineEnding::native(),
        (c, l) if c > l => LineEnding::CrLf,
        _ => LineEnding::Lf,
    }
}

/// Encodes the rope back into bytes with the given encoding (and BOM where applicable).
pub fn encode(rope: &Rope, encoding: Encoding) -> Vec<u8> {
    let mut out = Vec::with_capacity(rope.len_bytes() + 3);
    match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => {
            if encoding == Encoding::Utf8Bom {
                out.extend_from_slice(b"\xEF\xBB\xBF");
            }
            for chunk in rope.chunks() {
                out.extend_from_slice(chunk.as_bytes());
            }
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let le = encoding == Encoding::Utf16Le;
            out.extend_from_slice(if le { b"\xFF\xFE" } else { b"\xFE\xFF" });
            for chunk in rope.chunks() {
                for unit in chunk.encode_utf16() {
                    out.extend_from_slice(&if le {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    });
                }
            }
        }
        Encoding::Windows1252 => {
            let mut encoder = encoding_rs::WINDOWS_1252.new_encoder();
            for chunk in rope.chunks() {
                let mut buf = vec![0u8; chunk.len() + 16];
                let mut src = chunk;
                loop {
                    let (result, read, written, _) = encoder.encode_from_utf8(src, &mut buf, false);
                    out.extend_from_slice(&buf[..written]);
                    src = &src[read..];
                    if matches!(result, encoding_rs::CoderResult::InputEmpty) {
                        break;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(bytes: &[u8]) -> Decoded {
        let d = decode(bytes).unwrap();
        assert_eq!(
            encode(&d.rope, d.encoding),
            bytes,
            "round trip for {:?}",
            d.encoding
        );
        d
    }

    #[test]
    fn utf8_variants_round_trip() {
        let d = round_trip("fn main() {}\nlet ü = 1;\n".as_bytes());
        assert_eq!(
            (d.encoding, d.line_ending),
            (Encoding::Utf8, LineEnding::Lf)
        );
        let d = round_trip(b"\xEF\xBB\xBFa\r\nb\r\n");
        assert_eq!(
            (d.encoding, d.line_ending),
            (Encoding::Utf8Bom, LineEnding::CrLf)
        );
        assert_eq!(d.rope.to_string(), "a\r\nb\r\n");
    }

    #[test]
    fn mixed_line_endings_are_preserved() {
        let d = round_trip(b"a\r\nb\nc\r\nd\r\n");
        assert_eq!(d.line_ending, LineEnding::CrLf);
        assert_eq!(d.rope.len_lines(), 5);
    }

    #[test]
    fn utf16_with_and_without_bom() {
        let text = "héllo\r\nwörld";
        let mut le = vec![0xFF, 0xFE];
        let mut be = vec![0xFE, 0xFF];
        for u in text.encode_utf16() {
            le.extend_from_slice(&u.to_le_bytes());
            be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(round_trip(&le).encoding, Encoding::Utf16Le);
        assert_eq!(round_trip(&be).encoding, Encoding::Utf16Be);
        let d = decode(&le[2..]).unwrap();
        assert_eq!(d.encoding, Encoding::Utf16Le);
        assert_eq!(d.rope.to_string(), text);
    }

    #[test]
    fn invalid_utf8_falls_back_to_windows_1252() {
        let d = round_trip(b"caf\xE9 \x93quoted\x94\n");
        assert_eq!(d.encoding, Encoding::Windows1252);
        assert_eq!(d.rope.to_string(), "café \u{201c}quoted\u{201d}\n");
    }

    #[test]
    fn binary_is_refused() {
        assert_eq!(
            decode(b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00").err(),
            Some(DecodeError::Binary)
        );
    }

    #[test]
    fn empty_and_no_newline() {
        let d = round_trip(b"");
        assert_eq!(d.line_ending, LineEnding::native());
        round_trip(b"no newline at end");
    }
}
