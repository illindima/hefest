//! Problems a language server reports in a file: errors, warnings, hints.

/// How bad a problem is (most severe first, so `min` finds the worst).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    /// From an LSP `DiagnosticSeverity` (1 error … 4 hint); missing means error.
    pub fn from_lsp(n: Option<u64>) -> Self {
        match n {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }
}

/// One problem. Positions are 0-based lines and char columns in the document, `end`
/// exclusive (equal to `start` for a point).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub severity: Severity,
    pub message: String,
    /// Who reported it: `rustc`, `clippy`, `eslint`, `Pyright`…
    pub source: Option<String>,
    /// The rule or error code: `E0308`, `no-unused-vars`…
    pub code: Option<String>,
}

impl Diagnostic {
    /// The message's first line, with its source and code: `mismatched types [rustc E0308]`.
    pub fn summary(&self) -> String {
        let first = self.message.lines().next().unwrap_or_default().trim();
        format!("{first}{}", self.tag())
    }

    /// The whole message on one line, with its source and code.
    pub fn full(&self) -> String {
        let message = self
            .message
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        format!("{message}{}", self.tag())
    }

    /// ` [rustc E0308]`, or empty.
    fn tag(&self) -> String {
        match (&self.source, &self.code) {
            (Some(s), Some(c)) => format!(" [{s} {c}]"),
            (Some(s), None) => format!(" [{s}]"),
            (None, Some(c)) => format!(" [{c}]"),
            (None, None) => String::new(),
        }
    }

    /// Whether the problem touches `line` (one ending at the very start of a line does
    /// not touch that line).
    pub fn on_line(&self, line: usize) -> bool {
        let last = if self.end.0 > self.start.0 && self.end.1 == 0 {
            self.end.0 - 1
        } else {
            self.end.0.max(self.start.0)
        };
        self.start.0 <= line && line <= last
    }
}

/// Counts per severity: (errors, warnings, infos and hints).
pub fn counts(diags: &[Diagnostic]) -> (usize, usize, usize) {
    diags
        .iter()
        .fold((0, 0, 0), |(e, w, i), d| match d.severity {
            Severity::Error => (e + 1, w, i),
            Severity::Warning => (e, w + 1, i),
            Severity::Info | Severity::Hint => (e, w, i + 1),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag(severity: Severity, line: usize) -> Diagnostic {
        Diagnostic {
            start: (line, 4),
            end: (line, 9),
            severity,
            message: "mismatched types\nexpected `u32`".into(),
            source: Some("rustc".into()),
            code: Some("E0308".into()),
        }
    }

    #[test]
    fn summaries_counts_and_severities() {
        let d = diag(Severity::Error, 3);
        assert_eq!(d.summary(), "mismatched types [rustc E0308]");
        assert_eq!(d.full(), "mismatched types expected `u32` [rustc E0308]");
        assert!(d.on_line(3) && !d.on_line(4));
        let block = Diagnostic {
            start: (2, 0),
            end: (5, 0),
            ..d.clone()
        };
        assert!(block.on_line(2) && block.on_line(4) && !block.on_line(5));
        let all = [d, diag(Severity::Warning, 1), diag(Severity::Hint, 2)];
        assert_eq!(counts(&all), (1, 1, 1));
        assert_eq!(Severity::from_lsp(Some(2)), Severity::Warning);
        assert_eq!(Severity::from_lsp(None), Severity::Error);
        assert!(Severity::Error < Severity::Hint, "the worst sorts first");
    }
}
