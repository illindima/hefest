//! Finds credentials in text before it is saved as a note, so a key an agent saw in a log
//! does not end up committed in `.hefest/brain/`.

use std::sync::LazyLock;

use regex::Regex;

/// A credential found in text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secret {
    /// What it looks like ("AWS access key", "private key", ...).
    pub kind: &'static str,
    /// 1-based line.
    pub line: usize,
    /// Byte range in the text.
    pub start: usize,
    pub end: usize,
}

const PATTERNS: &[(&str, &str)] = &[
    (
        "private key",
        r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----[\s\S]*?(?:-----END (?:[A-Z]+ )?PRIVATE KEY-----|\z)",
    ),
    ("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    (
        "GitHub token",
        r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b",
    ),
    ("GitHub token", r"\bgithub_pat_[A-Za-z0-9_]{40,}\b"),
    ("GitLab token", r"\bglpat-[A-Za-z0-9_\-]{20,}\b"),
    ("Anthropic API key", r"\bsk-ant-[A-Za-z0-9_\-]{20,}"),
    ("OpenAI API key", r"\bsk-(?:proj-)?[A-Za-z0-9_\-]{32,}"),
    ("Slack token", r"\bxox[abprs]-[A-Za-z0-9\-]{10,}"),
    ("Stripe key", r"\b(?:sk|rk)_live_[A-Za-z0-9]{20,}\b"),
    ("Google API key", r"\bAIza[0-9A-Za-z_\-]{35}\b"),
    (
        "JSON web token",
        r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}",
    ),
    (
        "password in a URL",
        r"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s:/@]+:[^\s@/]{3,}@[^\s]+",
    ),
    (
        "secret assignment",
        r#"(?i)\b(?:password|passwd|secret|api[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret)\b\s*[:=]\s*["']?[^\s"'<>{}$]{8,}"#,
    ),
];

static COMPILED: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    PATTERNS
        .iter()
        .filter_map(|(kind, re)| match Regex::new(re) {
            Ok(r) => Some((*kind, r)),
            Err(e) => {
                tracing::error!("secret pattern {kind}: {e}");
                None
            }
        })
        .collect()
});

/// Values that look like assignments but are placeholders or code.
fn placeholder(s: &str) -> bool {
    let l = s.to_lowercase();
    if l.contains('(') || l.contains("::") || l.ends_with(';') {
        return true;
    }
    [
        "xxx",
        "changeme",
        "example",
        "placeholder",
        "your_",
        "your-",
        "<",
        "redacted",
        "****",
        "${",
        "env(",
    ]
    .iter()
    .any(|p| l.contains(p))
}

/// Every credential in `text`, in order.
pub fn scan(text: &str) -> Vec<Secret> {
    let mut found: Vec<Secret> = Vec::new();
    for (kind, re) in COMPILED.iter() {
        for m in re.find_iter(text) {
            if *kind == "secret assignment" && placeholder(m.as_str()) {
                continue;
            }
            // One finding per place (a JWT is also a "secret assignment", ...).
            if found.iter().any(|f| f.start < m.end() && m.start() < f.end) {
                continue;
            }
            found.push(Secret {
                kind,
                line: text[..m.start()].matches('\n').count() + 1,
                start: m.start(),
                end: m.end(),
            });
        }
    }
    found.sort_by_key(|f| f.start);
    found
}

/// `text` with every credential replaced by `[REDACTED <kind>]`.
pub fn redact(text: &str) -> (String, Vec<Secret>) {
    let found = scan(text);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for f in &found {
        out.push_str(&text[at..f.start]);
        out.push_str(&format!("[REDACTED {}]", f.kind));
        at = f.end;
    }
    out.push_str(&text[at..]);
    (out, found)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn finds_and_redacts_credentials() {
        let text = "deploy with\nAWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE\n\
                    token ghp_abcdefghijklmnopqrstuvwxyz0123456789AB\n\
                    db postgres://app:hunter22@db.internal/app\n\
                    api_key = \"s3cr3t-value-123\"\n\
                    password: changeme-later\n";
        let found = scan(text);
        let kinds: Vec<&str> = found.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [
                "AWS access key",
                "GitHub token",
                "password in a URL",
                "secret assignment"
            ]
        );
        assert_eq!(found[0].line, 2);
        let (red, _) = redact(text);
        assert!(!red.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(red.contains("[REDACTED GitHub token]"));
        assert!(
            red.contains("password: changeme-later"),
            "placeholders stay"
        );
    }

    #[test]
    fn private_keys_and_clean_text() {
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(scan(&format!("x\n{key}\ny"))[0].kind, "private key");
        assert!(scan("Use `cargo test`; the API key lives in the vault.").is_empty());
        assert!(scan("let password = read_password()?;").is_empty());
    }
}
