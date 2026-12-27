//! Source that a server has but no file holds: what .NET's own classes look like.
//!
//! `csharp-ls` names it with a URI of its own (`csharp:/…/decompiled/System.String.cs`) and
//! gives the text when asked. It is kept as a file, so that it opens like any other.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::client::{place_parts, pos};
use crate::position::unit_col;
use crate::{Encoding, Pos};

/// A place in such a text.
#[derive(Debug, Clone)]
pub struct Virtual {
    pub uri: String,
    at: Pos,
}

impl Virtual {
    pub fn parse(place: &Value) -> Option<Self> {
        let (uri, range) = place_parts(place)?;
        uri.starts_with("csharp:/").then_some(())?;
        Some(Self {
            uri: uri.to_string(),
            at: pos(&range["start"])?,
        })
    }

    /// The request for its text.
    pub fn question(&self) -> (&'static str, Value) {
        let params = json!({"textDocument": {"uri": self.uri}});
        ("csharp/metadata", params)
    }

    /// Writes the server's answer to a file under `dir`: the file, and the place in it.
    pub fn keep(
        &self,
        dir: &Path,
        answer: &Value,
        encoding: Encoding,
    ) -> io::Result<(PathBuf, Pos)> {
        let text = answer["source"].as_str();
        let text = text.ok_or_else(|| io::Error::other("the server gave no text"))?;
        // Projects may use different versions of the same thing.
        let mut hash = DefaultHasher::new();
        self.uri.hash(&mut hash);
        let dir = dir.join(format!("{:016x}", hash.finish()));
        let path = dir.join(file_name(&self.uri));
        if std::fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            hefest_sys::files::private_dir(&dir)?;
            let tmp = hefest_sys::files::temp_beside(&path, text.as_bytes())?;
            std::fs::rename(&tmp, &path).inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })?;
        }
        // The start of the file means that the server does not know where.
        let known = self.at.line > 0 || self.at.character > 0;
        let name = answer["symbolName"].as_str().unwrap_or_default();
        let found = (!known)
            .then(|| declaration(text, name, encoding))
            .flatten();
        Ok((path, found.unwrap_or(self.at)))
    }
}

/// A file name for the URI. The server chose it, so nothing in it may lead elsewhere.
fn file_name(uri: &str) -> String {
    let last = uri.rsplit(['/', '\\']).next().unwrap_or_default();
    let last = last.replace("%60", "_");
    let stem = last.strip_suffix(".cs").unwrap_or(&last);
    let plain = |c: char| {
        if c.is_alphanumeric() || c == '.' {
            c
        } else {
            '_'
        }
    };
    let stem: String = stem.chars().take(100).map(plain).collect();
    let first = stem.split('.').next().unwrap_or_default().to_uppercase();
    // Windows has devices of these names.
    let device = matches!(first.as_str(), "" | "CON" | "PRN" | "AUX" | "NUL")
        || first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT"));
    format!("{}{stem}.cs", if device { "_" } else { "" })
}

/// Where a type is declared in its source.
fn declaration(text: &str, symbol: &str, encoding: Encoding) -> Option<Pos> {
    let name = symbol.rsplit(['.', '+']).next()?.split('`').next()?;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        let words: Vec<&str> = line.split(|c| !word(c)).filter(|w| !w.is_empty()).collect();
        let declares = |w: &[&str]| {
            matches!(w[0], "class" | "struct" | "interface" | "enum" | "record") && w[1] == name
        };
        if words.windows(2).any(declares) {
            let col = line[..line.find(name)?].chars().count();
            return Some(Pos {
                line: u32::try_from(i).ok()?,
                character: unit_col(line, col, encoding),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_the_folder() {
        assert_eq!(
            file_name("csharp:/a/System.IO.File.cs"),
            "System.IO.File.cs"
        );
        assert_eq!(file_name("csharp:/a/.."), "_...cs");
        assert_eq!(file_name("csharp:/a/..\\x%2F..:s.cs"), "x_2F.._s.cs");
        assert_eq!(file_name("csharp:/a/Con.cs"), "_Con.cs");
        assert_eq!(file_name("csharp:/a/"), "_.cs");
    }
}
