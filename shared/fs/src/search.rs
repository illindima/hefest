//! Project-wide search (ripgrep's engine) over the indexed files, in parallel and
//! cancellable, streaming results in batches.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::sinks::UTF8;
use grep_searcher::{BinaryDetection, SearcherBuilder};

use hefest_core::model::files::Places;
use hefest_core::model::find::{Hit, SearchQuery, SearchStats};

const MAX_LINE_DISPLAY: usize = 300;

pub fn build_matcher(q: &SearchQuery) -> Result<RegexMatcher, String> {
    let mut b = RegexMatcherBuilder::new();
    match q.case_sensitive {
        None => {
            b.case_smart(true);
        }
        Some(sensitive) => {
            b.case_insensitive(!sensitive);
        }
    }
    b.fixed_strings(!q.regex);
    b.word(q.whole_word);
    b.build(&q.pattern).map_err(|e| e.to_string())
}

/// Searches text held in memory (an open document, edits included) as one file.
pub fn search_text(
    rel: &str,
    text: &str,
    query: &SearchQuery,
    max_hits: usize,
) -> Result<Vec<Hit>, String> {
    let matcher = build_matcher(query)?;
    let mut hits = Vec::new();
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if hits.len() >= max_hits {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let mut found = Vec::new();
        let _ = matcher.find_iter(trimmed.as_bytes(), |m| {
            if m.end() > m.start() {
                found.push(m.start()..m.end());
            }
            true
        });
        let Some(first) = found.first() else { continue };
        let indent = trimmed.len() - trimmed.trim_start().len();
        let shown: String = trimmed[indent..].chars().take(MAX_LINE_DISPLAY).collect();
        let col = trimmed[..first.start].chars().count();
        let ranges = found
            .into_iter()
            .filter(|m| m.start >= indent)
            .map(|m| m.start - indent..(m.end - indent).min(shown.len()))
            .filter(|m| m.start < m.end)
            .collect();
        hits.push(Hit {
            rel: rel.to_string(),
            line: i + 1,
            col,
            text: shown,
            ranges,
        });
    }
    Ok(hits)
}

/// A compiled file mask (see [`SearchQuery::mask`]).
#[derive(Debug, Clone)]
pub struct FileMask {
    include_names: globset::GlobSet,
    include_paths: globset::GlobSet,
    exclude_names: globset::GlobSet,
    exclude_paths: globset::GlobSet,
    any_include: bool,
}

impl FileMask {
    pub fn new(mask: &str) -> Result<FileMask, String> {
        let mut sets: [globset::GlobSetBuilder; 4] =
            std::array::from_fn(|_| globset::GlobSetBuilder::new());
        let mut any_include = false;
        for raw in mask
            .split([',', ' ', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (exclude, pat) = match raw.strip_prefix('!') {
                Some(p) => (true, p),
                None => (false, raw),
            };
            let glob = globset::GlobBuilder::new(pat)
                .literal_separator(true)
                .case_insensitive(cfg!(windows) || cfg!(target_os = "macos"))
                .build()
                .map_err(|e| format!("file mask {raw}: {e}"))?;
            let i = usize::from(exclude) * 2 + usize::from(pat.contains('/'));
            sets[i].add(glob);
            any_include |= !exclude;
        }
        let [include_names, include_paths, exclude_names, exclude_paths] =
            sets.map(|b| b.build().unwrap_or_else(|_| globset::GlobSet::empty()));
        Ok(FileMask {
            include_names,
            include_paths,
            exclude_names,
            exclude_paths,
            any_include,
        })
    }

    /// Whether a `/`-separated relative path passes the mask.
    pub fn matches(&self, rel: &str) -> bool {
        self.matches_any(&[rel])
    }

    /// The same for a file with several paths.
    fn matches_any(&self, rels: &[&str]) -> bool {
        let on = |names: &globset::GlobSet, paths: &globset::GlobSet| {
            rels.iter().any(|rel| {
                let name = rel.rsplit('/').next().unwrap_or(rel);
                names.is_match(name) || paths.is_match(rel)
            })
        };
        !on(&self.exclude_names, &self.exclude_paths)
            && (!self.any_include || on(&self.include_names, &self.include_paths))
    }
}

/// Searches `files`, as they are called in `places`. Batches of hits go to `on_batch` from the
/// calling thread, in no particular file order. Stops after `max_hits` or when `cancel`
/// is set.
pub fn search(
    places: &Places,
    files: &[String],
    query: &SearchQuery,
    max_hits: usize,
    cancel: &AtomicBool,
    mut on_batch: impl FnMut(Vec<Hit>),
) -> Result<SearchStats, String> {
    let matcher = build_matcher(query)?;
    let mask = FileMask::new(&query.mask)?;
    // A mask may begin at the folder, or name it.
    let picked = |f: &str| {
        let inner = places.split(f).map_or(f, |s| s.1);
        match places.many() {
            true => mask.matches_any(&[f, inner]),
            false => mask.matches(f),
        }
    };
    let some = places.some_of(&query.folders);
    let within = |f: &str| some.is_empty() || places.split(f).is_some_and(|s| some.contains(&s.0));
    let all = query.mask.trim().is_empty();
    let filtered: Vec<String>;
    let files = if all && some.is_empty() {
        files
    } else {
        let wanted = files.iter().filter(|f| within(f) && (all || picked(f)));
        filtered = wanted.cloned().collect();
        &filtered[..]
    };
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16);
    let next = AtomicUsize::new(0);
    let total = AtomicUsize::new(0);
    let searched = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<Vec<Hit>>();
    let files: Arc<[String]> = files.into();

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let tx = tx.clone();
            let matcher = matcher.clone();
            let files = Arc::clone(&files);
            let (next, total, searched) = (&next, &total, &searched);
            scope.spawn(move || {
                let mut searcher = SearcherBuilder::new()
                    .binary_detection(BinaryDetection::quit(b'\x00'))
                    .line_number(true)
                    .build();
                loop {
                    if cancel.load(Ordering::Relaxed) || total.load(Ordering::Relaxed) >= max_hits {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(rel) = files.get(i) else { break };
                    let path = places.abs(rel);
                    // A link may lead to a device or a pipe, which would never be done.
                    if !std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                        continue;
                    }
                    let mut hits = Vec::new();
                    let result = searcher.search_path(
                        &matcher,
                        &path,
                        UTF8(|line_no, line| {
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            let indent = trimmed.len() - trimmed.trim_start().len();
                            let shown: String =
                                trimmed[indent..].chars().take(MAX_LINE_DISPLAY).collect();
                            let mut found = Vec::new();
                            let _ = matcher.find_iter(trimmed.as_bytes(), |m| {
                                found.push(m.start()..m.end());
                                true
                            });
                            let col_byte = found.first().map_or(0, |m| m.start);
                            let ranges = found
                                .into_iter()
                                .filter(|m| m.start >= indent && m.end > m.start)
                                .map(|m| m.start - indent..(m.end - indent).min(shown.len()))
                                .filter(|m| m.start < m.end)
                                .collect();
                            hits.push(Hit {
                                rel: rel.clone(),
                                line: line_no as usize,
                                col: line[..col_byte.min(line.len())].chars().count(),
                                text: shown,
                                ranges,
                            });
                            Ok(total.load(Ordering::Relaxed) + hits.len() < max_hits
                                && !cancel.load(Ordering::Relaxed))
                        }),
                    );
                    searched.fetch_add(1, Ordering::Relaxed);
                    if let Err(e) = result {
                        tracing::trace!("search skipped {rel}: {e}");
                    }
                    if !hits.is_empty() {
                        total.fetch_add(hits.len(), Ordering::Relaxed);
                        if tx.send(hits).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        drop(tx);
        for batch in rx {
            on_batch(batch);
        }
    });

    let hits = total.load(Ordering::Relaxed);
    Ok(SearchStats {
        files_searched: searched.load(Ordering::Relaxed),
        hits: hits.min(max_hits),
        truncated: hits >= max_hits,
        cancelled: cancel.load(Ordering::Relaxed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::index::tests::tree;

    fn run(q: SearchQuery, max: usize) -> (Vec<Hit>, SearchStats) {
        let dir = tree(&["a.rs", "b/c.txt", "bin.dat"]);
        std::fs::write(
            dir.path().join("a.rs"),
            "fn main() {\n    let Needle = 1;\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b/c.txt"),
            "needle here\r\nand needle again\r\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("bin.dat"), b"needle\x00\x01\x02").unwrap();
        let idx = crate::scan(&Places::one(dir.path().into()));
        let mut hits = Vec::new();
        let stats = search(
            idx.places(),
            idx.files(),
            &q,
            max,
            &AtomicBool::new(false),
            |b| hits.extend(b),
        )
        .unwrap();
        hits.sort_by(|a, b| (&a.rel, a.line).cmp(&(&b.rel, b.line)));
        (hits, stats)
    }

    #[test]
    fn smart_case_literal_search() {
        let q = SearchQuery {
            pattern: "needle".into(),
            regex: false,
            case_sensitive: None,
            ..Default::default()
        };
        let (hits, stats) = run(q, 100);
        let found: Vec<(&str, usize, usize)> = hits
            .iter()
            .map(|h| (h.rel.as_str(), h.line, h.col))
            .collect();
        // Binary files are skipped; CRLF lines are trimmed for display.
        assert_eq!(
            found,
            vec![("a.rs", 2, 8), ("b/c.txt", 1, 0), ("b/c.txt", 2, 4)]
        );
        assert_eq!(hits[1].text, "needle here");
        assert_eq!(hits[0].ranges, vec![4..10], "relative to the trimmed text");
        assert_eq!(hits[2].ranges, vec![4..10]);
        assert_eq!(hits[0].text, "let Needle = 1;");
        assert_eq!(stats.files_searched, 3);
        assert!(!stats.truncated);
    }

    #[test]
    fn searches_text_in_memory() {
        let q = SearchQuery {
            pattern: "ab".into(),
            ..Default::default()
        };
        let hits = search_text("x.rs", "  ab ab\r\nnone\nAB\n", &q, 100).unwrap();
        let got: Vec<_> = hits
            .iter()
            .map(|h| (h.line, h.col, h.ranges.clone()))
            .collect();
        assert_eq!(got, vec![(1, 2, vec![0..2, 3..5]), (3, 0, vec![0..2])]);
        assert_eq!(hits[0].text, "ab ab");
    }

    #[test]
    fn whole_words_and_file_mask() {
        let q = SearchQuery {
            pattern: "need".into(),
            ..Default::default()
        };
        assert_eq!(run(q.clone(), 100).0.len(), 3);
        let word = SearchQuery {
            whole_word: true,
            ..q.clone()
        };
        assert!(run(word, 100).0.is_empty());
        let q = SearchQuery {
            pattern: "needle".into(),
            mask: "*.txt".into(),
            ..q
        };
        let (hits, _) = run(q.clone(), 100);
        assert!(hits.iter().all(|h| h.rel == "b/c.txt") && hits.len() == 2);
        let q = SearchQuery {
            mask: "!b/**".into(),
            ..q
        };
        let (hits, _) = run(q, 100);
        assert_eq!(
            hits.iter().map(|h| h.rel.as_str()).collect::<Vec<_>>(),
            vec!["a.rs"]
        );
        assert!(FileMask::new("*.{rs").is_err());
        let m = FileMask::new("*.rs, src/**, !*_test.rs").unwrap();
        assert!(m.matches("x/y.rs") && m.matches("src/a.toml") && !m.matches("a_test.rs"));
        assert!(!m.matches("doc/a.md"));
    }

    #[test]
    fn case_sensitive_regex_and_limit() {
        let q = SearchQuery {
            pattern: "N.edle".into(),
            regex: true,
            case_sensitive: None,
            ..Default::default()
        };
        assert_eq!(run(q, 100).0.len(), 1);
        let q = SearchQuery {
            pattern: "needle".into(),
            regex: false,
            case_sensitive: Some(true),
            ..Default::default()
        };
        assert_eq!(run(q, 100).0.len(), 2);
        let q = SearchQuery {
            pattern: "needle".into(),
            regex: false,
            case_sensitive: Some(false),
            ..Default::default()
        };
        let (hits, stats) = run(q, 2);
        assert!(hits.len() >= 2);
        assert!(stats.truncated);
    }

    #[test]
    fn invalid_regex_is_an_error() {
        let q = SearchQuery {
            pattern: "(".into(),
            regex: true,
            case_sensitive: None,
            ..Default::default()
        };
        assert!(build_matcher(&q).is_err());
    }

    #[test]
    fn several_folders_are_searched_and_masked_together() {
        let (web, api) = (tree(&["src/a.ts"]), tree(&["src/b.rs"]));
        std::fs::write(web.path().join("src/a.ts"), "needle").unwrap();
        std::fs::write(api.path().join("src/b.rs"), "needle").unwrap();
        let places = Places::new(web.path().into(), vec![api.path().into()]);
        let (a, b) = (&places.all()[0].name, &places.all()[1].name);
        let idx = crate::scan(&places);
        let look = |mask: &str, folders: &[&String]| {
            let query = SearchQuery {
                pattern: "needle".into(),
                mask: mask.into(),
                folders: folders.iter().map(|f| f.to_string()).collect(),
                ..SearchQuery::default()
            };
            let mut hits = Vec::new();
            let stop = AtomicBool::new(false);
            let give = |b: Vec<Hit>| hits.extend(b.into_iter().map(|h| h.rel));
            search(&places, idx.files(), &query, 10, &stop, give).unwrap();
            hits.sort();
            hits
        };
        let found = |mask: &str| look(mask, &[]);
        let (ts, rs) = (format!("{a}/src/a.ts"), format!("{b}/src/b.rs"));
        let mut both = [ts.clone(), rs.clone()];
        both.sort();
        assert_eq!(found(""), both);
        assert_eq!(found("*.ts"), [ts.as_str()]);
        // A mask begins at each folder, or names one.
        assert_eq!(found("src/**"), both);
        assert_eq!(found(&format!("{b}/**")), [rs.as_str()]);
        assert_eq!(found(&format!("!{a}/**")), [rs.as_str()]);
        // Only some of them. One that is not open any more leaves nothing out.
        assert_eq!(look("", &[b]), [rs.as_str()]);
        assert!(look("*.ts", &[b]).is_empty());
        assert_eq!(look("", &[a, b]), both);
        assert_eq!(look("", &[&"gone".to_string()]), both);
        assert_eq!(found("!src/*.rs"), [ts]);
    }
}
