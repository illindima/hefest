//! Per-file diffs and the operations that change the index or work tree: stage, unstage and
//! discard (whole files, hunks or single lines), and commit.

use hefest_diff::{FileDiff, LineKind};

use crate::{GitError, Repo, Result, Version};
use hefest_core::model::git::{CommitInfo, FileDiffView, PickedLine, Side};

/// Texts of both sides of a diff, decoded.
struct Pair {
    old: String,
    new: String,
    binary: bool,
    crlf_worktree: bool,
    /// The file is absent on the new side (deleted).
    new_missing: bool,
}

impl Repo {
    fn pair(&self, rel: &str, side: Side) -> Result<Pair> {
        let (old, new) = match side {
            Side::Unstaged => (
                self.read(rel, Version::Index)?,
                self.read(rel, Version::Worktree)?,
            ),
            Side::Staged => (
                self.read(rel, Version::Head)?,
                self.read(rel, Version::Index)?,
            ),
        };
        let new_missing = new.is_none();
        let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
        let binary = hefest_diff::is_binary(&old)
            || hefest_diff::is_binary(&new)
            || std::str::from_utf8(&old).is_err()
            || std::str::from_utf8(&new).is_err();
        let old = String::from_utf8_lossy(&old).into_owned();
        let mut new = String::from_utf8_lossy(&new).into_owned();
        // autocrlf: the index has LF, the checkout CRLF. Compare like git does.
        let crlf_worktree = side == Side::Unstaged
            && !old.contains('\r')
            && new.contains("\r\n")
            && new.matches('\n').count() == new.matches("\r\n").count();
        if crlf_worktree {
            new = new.replace("\r\n", "\n");
        }
        Ok(Pair {
            old,
            new,
            binary,
            crlf_worktree,
            new_missing,
        })
    }

    /// The diff of one file on one side, with `context` lines around changes.
    pub fn diff_file(&self, rel: &str, side: Side, context: u32) -> Result<FileDiffView> {
        let p = self.pair(rel, side)?;
        let diff = if p.binary {
            FileDiff::default()
        } else {
            hefest_diff::diff(&p.old, &p.new, context)
        };
        Ok(FileDiffView {
            path: rel.to_string(),
            side,
            diff,
            text: if p.binary { String::new() } else { p.new },
            binary: p.binary,
            crlf_worktree: p.crlf_worktree,
        })
    }

    // ---- whole files ------------------------------------------------------------------

    /// `git add -A` for these paths (new, modified and deleted files alike).
    pub fn stage(&self, paths: &[&str]) -> Result<()> {
        self.pathspec_cmd(&["add", "-A"], paths)
    }

    /// Files in conflict stay out of it: staging one says that it is resolved.
    pub fn stage_all(&self) -> Result<()> {
        let status = self.status()?;
        if status.conflicts().next().is_none() {
            return self.cli().run(["add", "-A"]).map(drop);
        }
        let changed = status.unstaged().chain(status.untracked());
        let changed: Vec<&str> = changed.map(|e| e.path.as_str()).collect();
        self.stage(&changed)
    }

    pub fn unstage(&self, paths: &[&str]) -> Result<()> {
        if self.has_head() {
            self.pathspec_cmd(&["restore", "--staged"], paths)
        } else {
            self.pathspec_cmd(&["rm", "--cached", "-r", "-q"], paths)
        }
    }

    pub fn unstage_all(&self) -> Result<()> {
        let status = self.status()?;
        // A reset would end the merge.
        if status.merging.is_some() {
            let staged: Vec<&str> = status.staged().map(|e| e.path.as_str()).collect();
            return self.unstage(&staged);
        }
        if self.has_head() {
            self.cli().run(["reset", "-q"]).map(drop)
        } else {
            self.cli()
                .run(["rm", "--cached", "-r", "-q", "--ignore-unmatch", "."])
                .map(drop)
        }
    }

    /// Throws away work-tree changes: tracked files go back to their index version,
    /// untracked files are deleted.
    pub fn discard(&self, paths: &[&str]) -> Result<()> {
        let (mut tracked, mut new) = (Vec::new(), Vec::new());
        for p in paths {
            if self.index_mode(p)?.is_some() {
                tracked.push(*p);
            } else {
                new.push(*p);
            }
        }
        // First what git may refuse.
        self.pathspec_cmd(&["restore", "--worktree"], &tracked)?;
        for p in new {
            if self.beyond_link(p) {
                return Err(GitError::Failed(format!("{p} is behind a link")));
            }
            match std::fs::remove_file(self.abs(p)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(GitError::Io(format!("{p}: {e}"))),
            }
        }
        Ok(())
    }

    /// Marks conflicted files as resolved (stages them).
    pub fn mark_resolved(&self, paths: &[&str]) -> Result<()> {
        self.pathspec_cmd(&["add"], paths)
    }

    /// Runs `git <args> --pathspec-from-file=-` with the paths on stdin: no command-line
    /// length limits (Windows' is 32k) and literal paths (no glob surprises).
    fn pathspec_cmd(&self, args: &[&str], paths: &[&str]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut input = Vec::new();
        for p in paths {
            input.extend_from_slice(p.as_bytes());
            input.push(0);
        }
        let mut full: Vec<&str> = vec!["--literal-pathspecs"];
        full.extend_from_slice(args);
        full.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        self.cli().run_bytes(full, Some(&input)).map(drop)
    }

    fn has_head(&self) -> bool {
        self.local().head_id().is_ok()
    }

    // ---- lines and hunks --------------------------------------------------------------

    /// Stages only the picked lines of the unstaged diff.
    pub fn stage_lines(&self, rel: &str, picked: &[PickedLine]) -> Result<()> {
        let p = self.line_pair(rel, Side::Unstaged)?;
        let diff = hefest_diff::diff(&p.old, &p.new, 0);
        let (sel, all) = select(&diff, picked);
        if all {
            return self.stage(&[rel]);
        }
        let new_index = hefest_diff::apply_selected(&p.old, &diff, |h, i| sel.contains(&(h, i)));
        self.write_index(rel, new_index.as_bytes())
    }

    /// Unstages only the picked lines of the staged diff.
    pub fn unstage_lines(&self, rel: &str, picked: &[PickedLine]) -> Result<()> {
        let p = self.line_pair(rel, Side::Staged)?;
        let diff = hefest_diff::diff(&p.old, &p.new, 0);
        let (sel, all) = select(&diff, picked);
        if all {
            return self.unstage(&[rel]);
        }
        let new_index = hefest_diff::apply_selected(&p.old, &diff, |h, i| !sel.contains(&(h, i)));
        self.write_index(rel, new_index.as_bytes())
    }

    /// Reverts only the picked lines of the unstaged diff in the work-tree file.
    pub fn discard_lines(&self, rel: &str, picked: &[PickedLine]) -> Result<()> {
        let p = self.line_pair(rel, Side::Unstaged)?;
        let diff = hefest_diff::diff(&p.old, &p.new, 0);
        let (sel, all) = select(&diff, picked);
        if all {
            return self.discard(&[rel]);
        }
        let mut text = hefest_diff::apply_selected(&p.old, &diff, |h, i| !sel.contains(&(h, i)));
        if p.crlf_worktree {
            text = text.replace('\n', "\r\n");
        }
        self.write_file(rel, &text)
    }

    /// Writes a file of the work tree, but nothing a link leads to.
    pub fn write_file(&self, rel: &str, text: &str) -> Result<()> {
        if self.beyond_link(rel) || self.link(rel).is_some() {
            return Err(GitError::Failed(format!("{rel} is a link or behind one")));
        }
        write_atomic(&self.abs(rel), text.as_bytes())
    }

    fn line_pair(&self, rel: &str, side: Side) -> Result<Pair> {
        let p = self.pair(rel, side)?;
        if p.binary {
            return Err(GitError::Failed(format!(
                "{rel} is binary: stage or discard the whole file"
            )));
        }
        let link = side == Side::Unstaged && self.link(rel).is_some();
        if link || self.index_mode(rel)? == Some(0o120000) {
            return Err(GitError::Failed(format!(
                "{rel} is a symlink: stage or discard it as a whole"
            )));
        }
        if p.new_missing && side == Side::Unstaged {
            return Err(GitError::Failed(format!(
                "{rel} was deleted: stage or discard the whole file"
            )));
        }
        Ok(p)
    }

    /// Writes `content` as the index version of `rel`, keeping its mode.
    fn write_index(&self, rel: &str, content: &[u8]) -> Result<()> {
        let oid = self.cli().run_bytes(
            ["hash-object", "-w", "--no-filters", "--stdin"],
            Some(content),
        )?;
        let oid = String::from_utf8_lossy(&oid).trim().to_string();
        let mode = match self.index_mode(rel)? {
            Some(m) => format!("{m:o}"),
            None if hefest_sys::process::is_executable(&self.abs(rel)) => "100755".into(),
            None => "100644".into(),
        };
        self.cli()
            .run([
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("{mode},{oid},{rel}"),
            ])
            .map(drop)
    }

    // ---- commits ----------------------------------------------------------------------

    /// Commits the index with `message` (amending `HEAD` if asked). Hooks run; their
    /// output comes back in the error if they fail.
    pub fn commit(&self, message: &str, amend: bool) -> Result<CommitInfo> {
        let mut args = vec!["commit", "-F", "-"];
        if amend {
            args.push("--amend");
        }
        self.cli().run_bytes(args, Some(message.as_bytes()))?;
        let out = self.cli().run(["log", "-1", "--format=%h%x00%s"])?;
        let (short, summary) = out.trim_end().split_once('\0').unwrap_or((out.trim(), ""));
        Ok(CommitInfo {
            short: short.to_string(),
            summary: summary.to_string(),
        })
    }
}

/// Maps picked lines onto `(hunk, line)` positions of `diff`. Also reports whether every
/// changed line was picked (then the whole-file operation is used, which handles
/// creations, deletions and modes exactly).
fn select(diff: &FileDiff, picked: &[PickedLine]) -> (Vec<(usize, usize)>, bool) {
    let mut sel = Vec::new();
    let mut changed = 0;
    for (h, hunk) in diff.hunks.iter().enumerate() {
        for (i, l) in hunk.lines.iter().enumerate() {
            let (added, number) = match l.kind {
                LineKind::Context => continue,
                LineKind::Added => (true, l.new),
                LineKind::Removed => (false, l.old),
            };
            changed += 1;
            let hit = picked
                .iter()
                .any(|p| p.added == added && Some(p.line) == number && p.text == l.text());
            if hit {
                sel.push((h, i));
            }
        }
    }
    let all = changed > 0 && sel.len() == changed;
    (sel, all)
}

/// Writes through a temp file in the same directory, then renames over the target.
fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let io = |e: std::io::Error| GitError::Io(format!("{}: {e}", path.display()));
    let tmp = hefest_sys::files::temp_beside(path, bytes).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })
}
