//! In-document search over the rope (no copy of the text), via regex-cursor.

use regex_cursor::engines::meta::Regex;
use regex_cursor::{Input, RopeyCursor};
use ropey::Rope;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    pub regex: bool,
    /// `None` = smart case (case-insensitive unless the query has an uppercase letter).
    pub case_sensitive: Option<bool>,
    pub whole_word: bool,
}

#[derive(Debug, Clone)]
pub struct Search {
    regex: Regex,
}

impl Search {
    pub fn new(query: &str, opts: SearchOptions) -> Result<Search, String> {
        if query.is_empty() {
            return Err("empty query".into());
        }
        let mut pattern = if opts.regex {
            query.to_string()
        } else {
            regex::escape(query)
        };
        if opts.whole_word {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        let sensitive = opts
            .case_sensitive
            .unwrap_or_else(|| query.chars().any(char::is_uppercase));
        if !sensitive {
            pattern = format!("(?i){pattern}");
        }
        // `(?m)` so `^`/`$` match at line boundaries, like every editor.
        let regex = Regex::new(&format!("(?m){pattern}")).map_err(|e| e.to_string())?;
        Ok(Search { regex })
    }

    /// Matches overlapping `byte_range`, as byte ranges.
    pub fn find_in(
        &self,
        rope: &Rope,
        byte_range: std::ops::Range<usize>,
    ) -> Vec<std::ops::Range<usize>> {
        let len = rope.len_bytes();
        let start = byte_range.start.min(len);
        let end = byte_range.end.min(len).max(start);
        let input = Input::new(RopeyCursor::new(rope.slice(..))).range(start..end);
        self.regex
            .find_iter(input)
            .filter(|m| m.end() > m.start())
            .map(|m| m.start()..m.end())
            .collect()
    }

    /// The first match starting at or after `from_byte`, wrapping around to the start.
    pub fn next(&self, rope: &Rope, from_byte: usize) -> Option<std::ops::Range<usize>> {
        let len = rope.len_bytes();
        let first = |range: std::ops::Range<usize>| {
            let input = Input::new(RopeyCursor::new(rope.slice(..))).range(range);
            self.regex
                .find_iter(input)
                .find(|m| m.end() > m.start())
                .map(|m| m.start()..m.end())
        };
        first(from_byte.min(len)..len).or_else(|| first(0..len))
    }

    /// The last match starting before `before_byte`, wrapping around to the end.
    pub fn prev(&self, rope: &Rope, before_byte: usize) -> Option<std::ops::Range<usize>> {
        let len = rope.len_bytes();
        // Scan in windows backwards so large files are not searched from the start.
        let mut window_end = before_byte.min(len);
        let mut window = 64 * 1024;
        loop {
            let start = window_end.saturating_sub(window);
            let found = self
                .find_in(rope, start..len)
                .into_iter()
                .rfind(|m| m.start < window_end && m.start >= start);
            if found.is_some() {
                return found;
            }
            if start == 0 {
                break;
            }
            window_end = start;
            window *= 2;
        }
        // Wrap: the last match in the whole document.
        if before_byte < len {
            return self.find_in(rope, before_byte..len).into_iter().next_back();
        }
        None
    }

    /// Counts matches, giving up at `limit` (returns `None` then).
    pub fn count(&self, rope: &Rope, limit: usize) -> Option<usize> {
        let input = Input::new(RopeyCursor::new(rope.slice(..)));
        let mut n = 0;
        for m in self.regex.find_iter(input) {
            if m.end() > m.start() {
                n += 1;
                if n >= limit {
                    return None;
                }
            }
        }
        Some(n)
    }
}

/// Expands `$1`/`${name}` style references when `regex` is set; otherwise literal.
pub fn replacement_text(
    rope: &Rope,
    m: std::ops::Range<usize>,
    query: &str,
    replacement: &str,
    opts: SearchOptions,
) -> String {
    if !opts.regex {
        return replacement.to_string();
    }
    let matched = rope.byte_slice(m).to_string();
    let sensitive = opts
        .case_sensitive
        .unwrap_or_else(|| query.chars().any(char::is_uppercase));
    let pattern = if sensitive {
        format!("(?m){query}")
    } else {
        format!("(?mi){query}")
    };
    match regex::Regex::new(&pattern) {
        Ok(re) => re.replace(&matched, replacement).into_owned(),
        Err(_) => replacement.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_smart_case_and_regex() {
        let rope = Rope::from_str("Foo foo f.o\nfoo");
        let s = Search::new("foo", SearchOptions::default()).unwrap();
        assert_eq!(s.find_in(&rope, 0..rope.len_bytes()).len(), 3);
        let s = Search::new("Foo", SearchOptions::default()).unwrap();
        assert_eq!(s.find_in(&rope, 0..rope.len_bytes()), vec![0..3]);
        let s = Search::new("f.o", SearchOptions::default()).unwrap();
        assert_eq!(s.find_in(&rope, 0..rope.len_bytes()), vec![8..11]);
        let s = Search::new(
            "^foo$",
            SearchOptions {
                regex: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(s.find_in(&rope, 0..rope.len_bytes()), vec![12..15]);
        assert!(
            Search::new(
                "(",
                SearchOptions {
                    regex: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn next_prev_wrap() {
        let rope = Rope::from_str("ab ab ab");
        let s = Search::new("ab", SearchOptions::default()).unwrap();
        assert_eq!(s.next(&rope, 1), Some(3..5));
        assert_eq!(s.next(&rope, 7), Some(0..2));
        assert_eq!(s.prev(&rope, 3), Some(0..2));
        assert_eq!(s.prev(&rope, 0), Some(6..8));
        assert_eq!(s.count(&rope, 100), Some(3));
        assert_eq!(s.count(&rope, 2), None);
    }

    #[test]
    fn whole_word_and_replacement() {
        let rope = Rope::from_str("cat catalog cat");
        let opts = SearchOptions {
            whole_word: true,
            ..Default::default()
        };
        let s = Search::new("cat", opts).unwrap();
        assert_eq!(s.find_in(&rope, 0..rope.len_bytes()).len(), 2);

        let rope = Rope::from_str("key=value");
        let opts = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert_eq!(
            replacement_text(&rope, 0..9, "(\\w+)=(\\w+)", "$2=$1", opts),
            "value=key"
        );
    }

    #[test]
    fn works_across_rope_chunks() {
        let text = format!("{}needle{}", "x".repeat(100_000), "y".repeat(100_000));
        let rope = Rope::from_str(&text);
        let s = Search::new("needle", SearchOptions::default()).unwrap();
        assert_eq!(s.next(&rope, 0), Some(100_000..100_006));
        assert_eq!(s.prev(&rope, rope.len_bytes()), Some(100_000..100_006));
    }
}
