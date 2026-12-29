//! Commit log (via `git log`, paged) and the lane layout of its graph.

use crate::{GitError, Repo, Result};
use hefest_core::model::git::{Commit, LineStory};
use hefest_diff::{FilePatch, FileStatus};

/// Bytes of whole files read along with a commit.
const MAX_TEXTS: u64 = 8 * 1024 * 1024;

/// With `-z`, every field ends with a NUL: the one character that cannot be in a name or a
/// subject. Any other would let the author of a commit make up fields, and further commits.
const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%D%x00%s";

/// A full commit id, which cannot be taken for an option.
fn is_oid(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses the output of `git log` with [`FORMAT`].
pub fn parse_log(out: &str) -> Vec<Commit> {
    let fields: Vec<&str> = out.split('\0').collect();
    fields
        .as_chunks::<7>()
        .0
        .iter()
        .filter_map(|f| {
            if !is_oid(f[0]) {
                return None;
            }
            Some(Commit {
                oid: f[0].to_string(),
                parents: f[1].split_whitespace().map(str::to_string).collect(),
                author: f[2].to_string(),
                email: f[3].to_string(),
                time: f[4].trim().parse().unwrap_or(0),
                refs: f[5]
                    .split(", ")
                    .filter(|r| !r.is_empty())
                    .map(str::to_string)
                    .collect(),
                summary: f[6].trim_end().to_string(),
            })
        })
        .collect()
}

impl Repo {
    /// `count` commits after skipping `skip`, newest first (date order keeps branches
    /// interleaved the way the graph expects). `all` includes every branch and tag.
    pub fn log(&self, skip: usize, count: usize, all: bool) -> Result<Vec<Commit>> {
        if self.local().head_id().is_err() && !all {
            return Ok(Vec::new()); // nothing committed yet
        }
        let skip = format!("--skip={skip}");
        let count = format!("--max-count={count}");
        let mut args = vec!["log", "-z", "--date-order", FORMAT, &skip, &count];
        if all {
            args.push("--all");
        }
        Ok(parse_log(&self.cli().run(args)?))
    }

    /// A commit's full message and its changes as per-file diffs (merges: against the
    /// first parent).
    pub fn show(&self, oid: &str) -> Result<(String, Vec<FilePatch>)> {
        if !is_oid(oid) {
            return Err(GitError::Failed(format!("{oid} is not a commit")));
        }
        let out = self.cli().run([
            "show",
            "--format=%B%x00",
            "-M",
            "--diff-merges=first-parent",
            "--no-ext-diff",
            "--no-textconv",
            // Otherwise git may start another one in a submodule, which follows its settings.
            "--submodule=short",
            "-p",
            "--end-of-options",
            oid,
        ])?;
        let (message, patch) = out.split_once('\0').unwrap_or((&out, ""));
        let mut files = hefest_diff::parse_patch(patch);
        // The patch can be read without them.
        if let Err(e) = self.add_texts(oid, &mut files) {
            tracing::warn!("no whole files for {oid}: {e}");
        }
        Ok((message.trim().to_string(), files))
    }

    /// A commit's message and date, and how much it changed.
    pub(crate) fn commit_story(&self, oid: &str) -> Result<LineStory> {
        if !is_oid(oid) {
            return Err(GitError::Failed(format!("{oid} is not a commit")));
        }
        let out = self.cli().run([
            "show",
            "--format=%B%x00%ad%x00",
            // `%-d` would be without the zero, but Windows does not know that.
            "--date=format-local:%d %B %Y, %H:%M",
            "-M",
            "--diff-merges=first-parent",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "--numstat",
            "--end-of-options",
            oid,
        ])?;
        let mut parts = out.splitn(3, '\0');
        let mut next = || parts.next().unwrap_or_default().trim().to_string();
        let mut story = LineStory {
            message: next(),
            date: next().trim_start_matches('0').to_string(),
            ..LineStory::default()
        };
        for file in next().lines() {
            let mut counts = file.split('\t');
            // `-` for binary files.
            let mut count = || counts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            story.files += 1;
            story.added += count();
            story.removed += count();
        }
        Ok(story)
    }

    /// What a commit did to one file.
    pub(crate) fn commit_patch(&self, oid: &str, path: &str) -> Result<Vec<FilePatch>> {
        if !is_oid(oid) {
            return Err(GitError::Failed(format!("{oid} is not a commit")));
        }
        let path = format!(":(literal,top){path}");
        let out = self.cli().run([
            "show",
            "--format=",
            "--diff-merges=first-parent",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "-p",
            "--end-of-options",
            oid,
            "--",
            &path,
        ])?;
        Ok(hefest_diff::parse_patch(&out))
    }

    /// Gives the files of a commit their whole text, so that more than the patch can be
    /// shown. Those past [`MAX_TEXTS`] go without.
    fn add_texts(&self, oid: &str, files: &mut [FilePatch]) -> Result<()> {
        let repo = self.local();
        let id = gix::ObjectId::from_hex(oid.as_bytes()).map_err(GitError::gix)?;
        let commit = repo.find_commit(id).map_err(GitError::gix)?;
        let tree = commit.tree().map_err(GitError::gix)?;
        let mut left = MAX_TEXTS;
        for f in files.iter_mut().filter(|f| !f.binary) {
            if f.status == FileStatus::Deleted {
                f.text = Some(String::new());
                continue;
            }
            // Links and submodules have no text of their own.
            let Ok(Some(entry)) = tree.lookup_entry_by_path(&f.new_path) else {
                continue;
            };
            if !entry.mode().is_blob() {
                continue;
            }
            let size = repo.find_header(entry.object_id()).map_err(GitError::gix)?;
            let Some(rest) = left.checked_sub(size.size()) else {
                continue;
            };
            left = rest;
            let blob = entry.object().map_err(GitError::gix)?;
            f.text = Some(String::from_utf8_lossy(&blob.data).into_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_records() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let out = format!(
            "{a}\0p1 p2\0Ada\0a@x\x001700000000\0HEAD -> main, origin/main\0Merge it\0{b}\0\0Bob\0b@x\x001600000000\0\0Root\0"
        );
        let log = parse_log(&out);
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].parents, vec!["p1", "p2"]);
        assert_eq!(log[0].refs, vec!["HEAD -> main", "origin/main"]);
        assert!(log[1].parents.is_empty() && log[1].refs.is_empty());
        assert_eq!(log[1].summary, "Root");
        assert!(parse_log(&out.replace(&a, "--output=x")).len() == 1);
    }
}
