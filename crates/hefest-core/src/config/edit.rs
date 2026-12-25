//! Changing one value of `config.yaml` and leaving all else as it was written.

use super::Config;

/// `text` with `key` of a section set to `value`, comments and all. The section goes by any of
/// `names`, and by the first if it is new. `change` does the same to what was read: anything else
/// that would come out differently, and the answer is `None`.
pub(super) fn set(
    text: &str,
    names: &[&str],
    key: &str,
    value: &str,
    change: impl FnOnce(&mut Config),
) -> Option<String> {
    let named = format!("{key}:");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let section = lines.iter().position(|l| {
        let mut rest = names
            .iter()
            .filter_map(|n| l.strip_prefix(n)?.strip_prefix(':'));
        let rest = rest.next().map(str::trim_start);
        rest.is_some_and(|r| r.is_empty() || r.starts_with('#'))
    });
    match section {
        Some(at) => {
            let inside = |l: &String| l.is_empty() || l.starts_with([' ', '#']);
            let end = lines[at + 1..].iter().position(|l| !inside(l));
            let end = end.map_or(lines.len(), |n| at + 1 + n);
            let found = lines[at + 1..end]
                .iter()
                .position(|l| l.trim_start().starts_with(&named));
            if let Some(n) = found {
                let line = &mut lines[at + 1 + n];
                let (start, rest) = line.split_once(':')?;
                let old = rest.split('#').next().unwrap_or_default();
                let comment = rest[old.len()..].to_string();
                let new = format!(" {value}");
                // The comments stay in their column.
                let wide = match comment.is_empty() {
                    true => 0,
                    false => old.len().max(new.len() + 1),
                };
                *line = format!("{start}:{new:wide$}{comment}");
            } else {
                let first = lines[at + 1..end].iter().find(|l| {
                    let l = l.trim_start();
                    !l.is_empty() && !l.starts_with('#')
                });
                let indent = first.map_or(2, |l| l.len() - l.trim_start().len());
                lines.insert(at + 1, format!("{:indent$}{named} {value}", ""));
            }
        }
        None => {
            if lines.last().is_some_and(|l| !l.is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("{}:", names.first()?));
            lines.push(format!("  {named} {value}"));
        }
    }
    let new = lines.join("\n") + "\n";
    // Only what does exactly this, and nothing else.
    let (mut was, _) = Config::from_yaml(text).ok()?;
    change(&mut was);
    (Config::from_yaml(&new).ok()?.0 == was).then_some(new)
}
