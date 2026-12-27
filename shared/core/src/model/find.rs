//! What a "Find in Files" search is for; the popup itself and the searching live in the UI
//! and the app.

use std::path::PathBuf;

/// Where to look.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FindScope {
    /// Every file in the workspace (minus ignored files).
    #[default]
    Project,
    /// One file, by absolute path (an open document is searched as edited).
    File(PathBuf),
}

/// Opens the Find in Files popup, prefilled.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FindRequest {
    /// Empty: the app fills in the focused editor's selection or word.
    pub query: String,
    pub regex: bool,
    /// `None` = smart case.
    pub case_sensitive: Option<bool>,
    pub whole_word: bool,
    pub scope: FindScope,
    /// A heading such as "Usages of `parse`"; `None` shows "Find in Files".
    pub title: Option<String>,
}

impl FindRequest {
    /// The whole project, prefilled from the editor (usable in statics).
    pub const PROJECT: FindRequest = FindRequest {
        query: String::new(),
        regex: false,
        case_sensitive: None,
        whole_word: false,
        scope: FindScope::Project,
        title: None,
    };
}

/// A project search: what to look for and where.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchQuery {
    pub pattern: String,
    pub regex: bool,
    /// `None` = smart case.
    pub case_sensitive: Option<bool>,
    /// Only whole words match.
    pub whole_word: bool,
    /// File mask: globs separated by commas or spaces, such as `*.rs, src/**`; a leading
    /// `!` excludes (`!*.lock`). Globs without `/` match the file name, others the path.
    pub mask: String,
    /// The open folders to look in, by their names in `Places`. None, or none that is open: all.
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub rel: String,
    /// 1-based line number.
    pub line: usize,
    /// 0-based char column of the first match on the line.
    pub col: usize,
    /// The line, trimmed and capped for display.
    pub text: String,
    /// Byte ranges of every match within `text`.
    pub ranges: Vec<std::ops::Range<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchStats {
    pub files_searched: usize,
    pub hits: usize,
    pub truncated: bool,
    pub cancelled: bool,
}
