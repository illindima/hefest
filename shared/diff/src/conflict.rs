//! Merge-conflict markers: parsing a conflicted file into clean text and conflicts, and
//! writing it back with each conflict resolved (or left as markers).

/// One region of a conflicted file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// Text outside conflicts, with line terminators.
    Text(String),
    Conflict(Conflict),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Label after `<<<<<<<` (usually `HEAD`) and after `>>>>>>>` (the other branch).
    pub ours_label: String,
    pub theirs_label: String,
    pub ours: String,
    /// The common ancestor, with `merge.conflictStyle = diff3` / `zdiff3`.
    pub base: Option<String>,
    pub base_label: Option<String>,
    pub theirs: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Resolution {
    /// Keep the markers.
    #[default]
    Unresolved,
    Ours,
    Theirs,
    /// Ours, then theirs.
    Both,
    /// Theirs, then ours.
    BothReversed,
    /// Written by hand.
    Own(String),
}

const OURS: &str = "<<<<<<<";
const BASE: &str = "|||||||";
const SEP: &str = "=======";
const THEIRS: &str = ">>>>>>>";

/// A marker line: exactly seven marker characters, then end of line or a space and a label.
fn marker<'a>(line: &'a str, m: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(m)?;
    let rest = rest.trim_end_matches(['\n', '\r']);
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(' ')
    }
}

/// Splits a file into text and conflicts. Returns `None` when there are no complete
/// conflict blocks (an unmatched marker is treated as text).
pub fn parse_conflicts(text: &str) -> Option<Vec<Segment>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = Vec::new();
    let mut clean = String::new();
    let mut found = false;
    let mut i = 0;
    while i < lines.len() {
        if let Some(label) = marker(lines[i], OURS)
            && let Some((conflict, next)) = parse_block(&lines, i, label)
        {
            if !clean.is_empty() {
                out.push(Segment::Text(std::mem::take(&mut clean)));
            }
            out.push(Segment::Conflict(conflict));
            found = true;
            i = next;
            continue;
        }
        clean.push_str(lines[i]);
        i += 1;
    }
    if !clean.is_empty() {
        out.push(Segment::Text(clean));
    }
    found.then_some(out)
}

fn parse_block(lines: &[&str], start: usize, label: &str) -> Option<(Conflict, usize)> {
    let mut c = Conflict {
        ours_label: label.to_string(),
        theirs_label: String::new(),
        ours: String::new(),
        base: None,
        base_label: None,
        theirs: String::new(),
    };
    #[derive(PartialEq)]
    enum Part {
        Ours,
        Base,
        Theirs,
    }
    let mut part = Part::Ours;
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        if part == Part::Ours
            && let Some(l) = marker(line, BASE)
        {
            part = Part::Base;
            c.base = Some(String::new());
            c.base_label = Some(l.to_string());
        } else if part != Part::Theirs && marker(line, SEP) == Some("") {
            part = Part::Theirs;
        } else if part == Part::Theirs
            && let Some(l) = marker(line, THEIRS)
        {
            c.theirs_label = l.to_string();
            return Some((c, i + 1));
        } else if marker(line, OURS).is_some() {
            return None; // nested or unterminated: leave as text
        } else {
            match part {
                Part::Ours => c.ours.push_str(line),
                Part::Base => c.base.get_or_insert_with(String::new).push_str(line),
                Part::Theirs => c.theirs.push_str(line),
            }
        }
    }
    None
}

/// Writes segments back, applying `choices[i]` to the i-th conflict (missing choices count
/// as unresolved).
pub fn resolve(segments: &[Segment], choices: &[Resolution]) -> String {
    let mut out = String::new();
    let eol = detect_eol(segments);
    let mut n = 0;
    for seg in segments {
        match seg {
            Segment::Text(t) => out.push_str(t),
            Segment::Conflict(c) => {
                let choice = choices.get(n).unwrap_or(&Resolution::Unresolved);
                n += 1;
                match choice {
                    Resolution::Ours => out.push_str(&c.ours),
                    Resolution::Theirs => out.push_str(&c.theirs),
                    Resolution::Both => {
                        push_joined(&mut out, &c.ours, eol);
                        out.push_str(&c.theirs);
                    }
                    Resolution::BothReversed => {
                        push_joined(&mut out, &c.theirs, eol);
                        out.push_str(&c.ours);
                    }
                    Resolution::Own(text) => {
                        let text = text.replace("\r\n", "\n").replace('\n', eol);
                        push_joined(&mut out, &text, eol);
                    }
                    Resolution::Unresolved => {
                        let line = |m: &str, label: &str| {
                            if label.is_empty() {
                                format!("{m}{eol}")
                            } else {
                                format!("{m} {label}{eol}")
                            }
                        };
                        out.push_str(&line(OURS, &c.ours_label));
                        push_joined(&mut out, &c.ours, eol);
                        if let Some(base) = &c.base {
                            out.push_str(&line(BASE, c.base_label.as_deref().unwrap_or("")));
                            push_joined(&mut out, base, eol);
                        }
                        out.push_str(&line(SEP, ""));
                        push_joined(&mut out, &c.theirs, eol);
                        out.push_str(&line(THEIRS, &c.theirs_label));
                    }
                }
            }
        }
    }
    out
}

/// Appends `text`, making sure it ends with a line terminator.
fn push_joined(out: &mut String, text: &str, eol: &str) {
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        out.push_str(eol);
    }
}

fn detect_eol(segments: &[Segment]) -> &'static str {
    let sample = segments.iter().find_map(|s| match s {
        Segment::Text(t) if t.contains('\n') => Some(t.as_str()),
        Segment::Conflict(c) if c.ours.contains('\n') => Some(c.ours.as_str()),
        _ => None,
    });
    match sample {
        Some(t) if t.contains("\r\n") => "\r\n",
        _ => "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "top\n<<<<<<< HEAD\nours 1\nours 2\n=======\ntheirs\n>>>>>>> feature\nmiddle\n<<<<<<< HEAD\na\n||||||| base\nb\n=======\nc\n>>>>>>> feature\nend\n";

    #[test]
    fn parses_two_way_and_diff3() {
        let segs = parse_conflicts(FILE).unwrap();
        assert_eq!(segs.len(), 5);
        let Segment::Conflict(c) = &segs[1] else {
            panic!("expected conflict")
        };
        assert_eq!(c.ours, "ours 1\nours 2\n");
        assert_eq!(c.theirs, "theirs\n");
        assert_eq!(
            (c.ours_label.as_str(), c.theirs_label.as_str()),
            ("HEAD", "feature")
        );
        let Segment::Conflict(c) = &segs[3] else {
            panic!("expected conflict")
        };
        assert_eq!(c.base.as_deref(), Some("b\n"));
    }

    #[test]
    fn resolutions_and_round_trip() {
        let segs = parse_conflicts(FILE).unwrap();
        assert_eq!(
            resolve(&segs, &[]),
            FILE,
            "unresolved writes the markers back"
        );
        let out = resolve(&segs, &[Resolution::Theirs, Resolution::Both]);
        assert_eq!(out, "top\ntheirs\nmiddle\na\nc\nend\n");
        let out = resolve(&segs, &[Resolution::Ours, Resolution::BothReversed]);
        assert_eq!(out, "top\nours 1\nours 2\nmiddle\nc\na\nend\n");
    }

    #[test]
    fn no_or_broken_markers() {
        assert!(parse_conflicts("plain\n").is_none());
        assert!(parse_conflicts("<<<<<<< HEAD\nno end\n").is_none());
        // "========" (eight) is not a separator; a marker needs exactly seven chars.
        assert!(parse_conflicts("<<<<<<< a\nx\n========\ny\n").is_none());
        let crlf = "<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> b\r\n";
        let segs = parse_conflicts(crlf).unwrap();
        assert_eq!(resolve(&segs, &[]), crlf);
    }
}
