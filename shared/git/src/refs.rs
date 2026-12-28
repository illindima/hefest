//! Branches, stashes, worktrees, remotes (fetch/pull/push/clone) and blame.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::cli::BLAME;
use crate::{Cli, GitError, Repo, Result, Version};
use hefest_core::model::git::{Blame, BlameLine, Branch, Change, LineStory, Stash, Worktree};
use hefest_diff::{DiffLine, LineKind};
use std::sync::Arc;

const BRANCH_FORMAT: &str = "--format=%(HEAD)%00%(refname)%00%(refname:short)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(committerdate:unix)%00%(contents:subject)";

/// Parses `git for-each-ref` output in [`BRANCH_FORMAT`].
pub fn parse_branches(out: &str) -> Vec<Branch> {
    out.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\0').collect();
            if f.len() < 7 || f[1].ends_with("/HEAD") {
                return None;
            }
            let track = f[4];
            let (mut ahead, mut behind) = (0, 0);
            for part in track.split(',') {
                let mut w = part.split_whitespace();
                match (w.next(), w.next().and_then(|n| n.parse().ok())) {
                    (Some("ahead"), Some(n)) => ahead = n,
                    (Some("behind"), Some(n)) => behind = n,
                    _ => {}
                }
            }
            Some(Branch {
                name: f[2].to_string(),
                remote: f[1].starts_with("refs/remotes/"),
                head: f[0] == "*",
                upstream: (!f[3].is_empty()).then(|| f[3].to_string()),
                ahead,
                behind,
                gone: track == "gone",
                time: f[5].trim().parse().unwrap_or(0),
                summary: f[6].to_string(),
            })
        })
        .collect()
}

/// Parses `git worktree list --porcelain`.
pub fn parse_worktrees(out: &str) -> Vec<Worktree> {
    let mut all = Vec::new();
    for block in out.split("\n\n") {
        let mut wt = Worktree {
            path: PathBuf::new(),
            branch: None,
            head: String::new(),
            bare: false,
            locked: false,
        };
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                wt.path = PathBuf::from(p);
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                wt.head = h.to_string();
            } else if let Some(b) = line.strip_prefix("branch ") {
                wt.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if line == "bare" {
                wt.bare = true;
            } else if line.starts_with("locked") {
                wt.locked = true;
            }
        }
        if !wt.path.as_os_str().is_empty() {
            all.push(wt);
        }
    }
    all
}

/// Lines of a change shown beside a line.
const CHANGE: usize = 8;

/// The change a line is part of, with a line around it.
fn around(lines: &[DiffLine], at: usize) -> Vec<(char, String)> {
    let same = |l: &&DiffLine| l.kind != LineKind::Context;
    let from = at - lines[..at].iter().rev().take_while(same).count();
    let to = at + lines[at..].iter().take_while(same).count().max(1);
    let (from, to) = (from.saturating_sub(1), (to + 1).min(lines.len()));
    // A long one is cut to what is near.
    let from = from.max((at + CHANGE / 3).saturating_sub(CHANGE));
    let to = to.min(from + CHANGE);
    let one = |l: &DiffLine| {
        let sign = match l.kind {
            LineKind::Context => ' ',
            LineKind::Added => '+',
            LineKind::Removed => '-',
        };
        (sign, l.raw.trim_end_matches(['\n', '\r']).to_string())
    };
    lines[from..to].iter().map(one).collect()
}

/// Parses `git blame --porcelain`: the text, and who wrote each line.
pub fn parse_blame(out: &str) -> Blame {
    use std::collections::HashMap;
    #[derive(Default, Clone)]
    struct Info {
        author: String,
        time: i64,
        summary: String,
        path: Arc<str>,
    }
    let mut infos: HashMap<Arc<str>, Info> = HashMap::new();
    let (mut lines, mut text) = (Vec::new(), String::new());
    let mut current: Option<(Arc<str>, usize)> = None;
    for line in out.lines() {
        if let Some(content) = line.strip_prefix('\t') {
            text.push_str(content.strip_suffix('\r').unwrap_or(content));
            text.push('\n');
            if let Some((oid, line)) = current.take() {
                let info = infos.get(&oid).cloned().unwrap_or_default();
                let uncommitted = oid.bytes().all(|b| b == b'0');
                lines.push(BlameLine {
                    short: hefest_core::model::git::short(&oid).to_string(),
                    author: if uncommitted {
                        "You".into()
                    } else {
                        info.author
                    },
                    time: info.time,
                    summary: info.summary,
                    uncommitted,
                    oid,
                    path: info.path,
                    line,
                });
            }
            continue;
        }
        let mut words = line.split(' ');
        let first = words.next().unwrap_or("");
        if matches!(first.len(), 40 | 64) && first.bytes().all(|b| b.is_ascii_hexdigit()) {
            let line = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let known = infos.get_key_value(first).map(|(oid, _)| oid.clone());
            let oid = known.unwrap_or_else(|| Arc::from(first));
            infos.entry(oid.clone()).or_default();
            current = Some((oid, line));
            continue;
        }
        let Some((oid, _)) = &current else { continue };
        let info = infos.entry(oid.clone()).or_default();
        if let Some(a) = line.strip_prefix("author ") {
            info.author = a.to_string();
        } else if let Some(t) = line.strip_prefix("author-time ") {
            info.time = t.parse().unwrap_or(0);
        } else if let Some(s) = line.strip_prefix("summary ") {
            info.summary = s.to_string();
        } else if let Some(f) = line.strip_prefix("filename ") {
            info.path = Arc::from(f);
        }
    }
    Blame {
        commit: None,
        text,
        lines,
    }
}

impl Repo {
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let out = self.cli().run([
            "for-each-ref",
            "--sort=-committerdate",
            BRANCH_FORMAT,
            "refs/heads",
            "refs/remotes",
        ])?;
        Ok(parse_branches(&out))
    }

    /// Checks out a branch. A remote branch (`origin/x`) gets a local tracking branch
    /// `x`, or switches to `x` if it already exists.
    pub fn switch(&self, name: &str, remote: bool) -> Result<()> {
        if remote {
            let local = name.split_once('/').map_or(name, |(_, b)| b);
            let exists = self
                .cli()
                .run([
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{local}"),
                ])
                .is_ok();
            if exists {
                return self.cli().run(["switch", local]).map(drop);
            }
            return self.cli().run(["switch", "--track", name]).map(drop);
        }
        self.cli().run(["switch", name]).map(drop)
    }

    pub fn create_branch(&self, name: &str) -> Result<()> {
        self.cli().run(["switch", "-c", name]).map(drop)
    }

    pub fn delete_branch(&self, name: &str, force: bool) -> Result<()> {
        let flag = if force { "-D" } else { "-d" };
        self.cli().run(["branch", flag, name]).map(drop)
    }

    pub fn stashes(&self) -> Result<Vec<Stash>> {
        let out = self
            .cli()
            .run(["stash", "list", "--format=%gd%x00%ct%x00%gs"])?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\0');
                Some(Stash {
                    name: f.next()?.to_string(),
                    time: f.next()?.parse().unwrap_or(0),
                    message: f.next().unwrap_or("").to_string(),
                })
            })
            .collect())
    }

    /// Stashes all changes, untracked files included.
    pub fn stash_push(&self, message: Option<&str>) -> Result<()> {
        let mut args = vec!["stash", "push", "--include-untracked"];
        if let Some(m) = message.filter(|m| !m.is_empty()) {
            args.extend(["-m", m]);
        }
        self.cli().run(args).map(drop)
    }

    pub fn stash_pop(&self, name: &str) -> Result<()> {
        self.cli().run(["stash", "pop", name]).map(drop)
    }

    pub fn stash_apply(&self, name: &str) -> Result<()> {
        self.cli().run(["stash", "apply", name]).map(drop)
    }

    pub fn stash_drop(&self, name: &str) -> Result<()> {
        self.cli().run(["stash", "drop", name]).map(drop)
    }

    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        Ok(parse_worktrees(&self.cli().run([
            "worktree",
            "list",
            "--porcelain",
        ])?))
    }

    /// Who last changed each line of the work-tree file.
    /// Who wrote each line of a file, as of the last commit.
    ///
    /// Not of the file in the folder: git would run it through the filters that the
    /// repository's settings name, and could tell nothing about a new file.
    pub fn blame(&self, rel: &str) -> Result<Blame> {
        let commit = self.head_commit();
        let mut path = rel.to_string();
        if self.read(rel, Version::Head)?.is_none() {
            let status = self.status()?;
            let moved = status.entries.into_iter().find(|e| e.path == rel);
            match moved.and_then(|e| e.staged) {
                Some(Change::Renamed { from }) => path = from,
                _ => {
                    return Ok(Blame {
                        commit,
                        ..Blame::default()
                    });
                }
            }
        }
        let args = [BLAME, &[&path]].concat();
        Ok(Blame {
            commit,
            ..parse_blame(&self.cli().run(args)?)
        })
    }

    /// More about the commit that wrote a line.
    pub fn story(&self, of: &BlameLine) -> Result<LineStory> {
        let mut story = self.commit_story(&of.oid)?;
        let line = u32::try_from(of.line).unwrap_or(0);
        let changed = self.commit_patch(&of.oid, &of.path)?;
        let hunks = changed.iter().flat_map(|f| &f.diff.hunks);
        let at = |h: &hefest_diff::Hunk| h.lines.iter().position(|l| l.new == Some(line));
        if let Some((hunk, at)) = hunks.into_iter().find_map(|h| Some((h, at(h)?))) {
            story.change = around(&hunk.lines, at);
        }
        Ok(story)
    }

    /// The commit the work is based on, if there is one yet.
    pub fn head_commit(&self) -> Option<String> {
        self.local().head_id().ok().map(|id| id.to_string())
    }

    pub fn remotes(&self) -> Result<Vec<String>> {
        Ok(self
            .cli()
            .run(["remote"])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    pub fn fetch(&self, cancel: &AtomicBool, progress: impl FnMut(&str)) -> Result<String> {
        self.cli().run_progress(
            ["fetch", "--all", "--prune", "--progress"],
            cancel,
            progress,
        )
    }

    /// `git pull` as configured (merge or rebase); never opens an editor.
    pub fn pull(&self, cancel: &AtomicBool, progress: impl FnMut(&str)) -> Result<String> {
        self.cli()
            .run_progress(["pull", "--no-edit", "--progress"], cancel, progress)
    }

    /// Pushes the current branch; one without an upstream is published to `origin` (or
    /// the only remote) and starts tracking it.
    pub fn push(&self, cancel: &AtomicBool, progress: impl FnMut(&str)) -> Result<String> {
        let status = self.status()?;
        if status.upstream.is_some() {
            return self
                .cli()
                .run_progress(["push", "--progress"], cancel, progress);
        }
        let remotes = self.remotes()?;
        let remote = if remotes.iter().any(|r| r == "origin") {
            "origin".to_string()
        } else if remotes.len() == 1 {
            remotes[0].clone()
        } else if remotes.is_empty() {
            return Err(GitError::Failed(
                "This repository has no remote to push to".into(),
            ));
        } else {
            return Err(GitError::Failed(
                "Several remotes and no upstream: set one with git push -u <remote>".into(),
            ));
        };
        self.cli().run_progress(
            ["push", "--progress", "-u", &remote, "HEAD"],
            cancel,
            progress,
        )
    }
}

/// Clones `url` into `dest` (which must not exist or be empty), streaming progress.
pub fn clone(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(&str),
) -> Result<()> {
    let parent = dest.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| GitError::Io(e.to_string()))?;
    let dest = dest.to_string_lossy().into_owned();
    Cli::new(parent)
        .run_progress(["clone", "--progress", "--", url, &dest], cancel, progress)
        .map(drop)
}

/// The folder name `git clone` would pick for `url`.
pub fn clone_dir_name(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':', '\\']).next().unwrap_or(trimmed);
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.is_empty() {
        "repo".to_string()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_parse() {
        let out = "*\0refs/heads/main\0main\0origin/main\0ahead 1, behind 2\x00100\0Tip\n \0refs/heads/old\0old\0origin/old\0gone\x0050\0Old\n \0refs/remotes/origin/HEAD\0origin\0\0\x000\0\n \0refs/remotes/origin/main\0origin/main\0\0\x0090\0Tip\n";
        let b = parse_branches(out);
        assert_eq!(b.len(), 3);
        assert!(b[0].head && !b[0].remote);
        assert_eq!((b[0].ahead, b[0].behind), (1, 2));
        assert!(b[1].gone);
        assert!(b[2].remote && b[2].upstream.is_none());
    }

    #[test]
    fn worktrees_parse() {
        let out = "worktree /src/app\nHEAD abc\nbranch refs/heads/main\n\nworktree /src/app-wt\nHEAD def\ndetached\nlocked\n";
        let w = parse_worktrees(out);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert!(w[1].branch.is_none() && w[1].locked);
    }

    #[test]
    fn blame_parse_reuses_commit_info() {
        let a = "a".repeat(40);
        let z = "0".repeat(40);
        let out = format!(
            "{a} 1 1 2\nauthor Ada\nauthor-time 100\nsummary First\nfilename f\n\tline one\n{a} 2 2\n\tline two\n{z} 3 3 1\nauthor Not Committed Yet\nauthor-time 200\nsummary Version of f from f\nfilename f\n\tnew\n"
        );
        let blame = parse_blame(&out);
        assert_eq!(blame.text, "line one\nline two\nnew\n");
        let b = blame.lines;
        assert_eq!(b.len(), 3);
        assert_eq!(
            (b[1].author.as_str(), b[1].summary.as_str()),
            ("Ada", "First")
        );
        assert!(b[2].uncommitted && b[2].author == "You");
    }

    #[test]
    fn clone_names() {
        assert_eq!(clone_dir_name("https://github.com/a/hefest.git"), "hefest");
        assert_eq!(clone_dir_name("git@github.com:a/b.git/"), "b");
        assert_eq!(clone_dir_name("/local/path/repo"), "repo");
    }
}
