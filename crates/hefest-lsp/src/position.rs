//! Positions: servers count columns in UTF-16 code units (the default) or, when both
//! sides agree on it, UTF-8 bytes. Hefest counts chars.

/// A position as the server sends it: 0-based line and column in its encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: u32,
    pub character: u32,
}

/// The column unit agreed at initialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
}

impl Encoding {
    pub fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("utf-8") => Encoding::Utf8,
            _ => Encoding::Utf16,
        }
    }
}

/// The char column of `col` (in `enc` units) on `line` (its text, a line break may
/// follow). Past the end, or inside a char, it lands on the next char boundary at most
/// the line's length.
pub fn char_col(line: &str, col: u32, enc: Encoding) -> usize {
    let line = line.trim_end_matches(['\n', '\r']);
    let target = col as usize;
    let mut units = 0;
    for (i, c) in line.chars().enumerate() {
        if units >= target {
            return i;
        }
        units += match enc {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
        };
    }
    line.chars().count()
}

/// The other way: char `col` of `line` in `enc` units.
pub fn unit_col(line: &str, col: usize, enc: Encoding) -> u32 {
    let units = line.chars().take(col).map(|c| match enc {
        Encoding::Utf8 => c.len_utf8(),
        Encoding::Utf16 => c.len_utf16(),
    });
    u32::try_from(units.sum::<usize>()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_in_both_encodings() {
        // "é" is 2 UTF-8 bytes and 1 UTF-16 unit; "😀" is 4 bytes and 2 units.
        let line = "aé😀b\n";
        assert_eq!(char_col(line, 0, Encoding::Utf16), 0);
        assert_eq!(char_col(line, 2, Encoding::Utf16), 2);
        assert_eq!(char_col(line, 4, Encoding::Utf16), 3);
        assert_eq!(char_col(line, 3, Encoding::Utf8), 2);
        assert_eq!(char_col(line, 7, Encoding::Utf8), 3);
        assert_eq!(unit_col(line, 3, Encoding::Utf16), 4);
        assert_eq!(unit_col(line, 3, Encoding::Utf8), 7);
        // Past the end: the end of the line, never the line break.
        assert_eq!(char_col(line, 99, Encoding::Utf16), 4);
        assert_eq!(char_col("", 5, Encoding::Utf8), 0);
        assert_eq!(Encoding::from_name(Some("utf-8")), Encoding::Utf8);
        assert_eq!(Encoding::from_name(None), Encoding::Utf16);
    }
}
