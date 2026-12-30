//! Repository status: the branch, its upstream, an operation in progress, and every changed
//! path with its staged and unstaged change.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crate::{Due, GitError, Repo, Result};
use hefest_core::model::git::{Change, Clash, Entry, Head, Operation, Status};

/// After this long everything is looked at again, whatever was heard of.
const TRUSTED_FOR: Duration = Duration::from_secs(120);

/// What was seen last, and git's own files as they were just before.
#[derive(Debug)]
pub(crate) struct Seen {
    status: Status,
    own: Vec<Option<(SystemTime, u64)>>,
    /// When everything was looked at.
    since: Instant,
}

impl Repo {
    /// The status, when only what is due may have changed in the folder since the last time.
    /// What git itself did (a commit, something staged) is noticed.
    pub fn look(&self, due: &Due) -> Result<Status> {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let head = seen.as_ref().map(|s| s.status.head.clone());
        let own = self.own_files(head.as_ref());
        if let (Some(last), Due::These(paths)) = (seen.as_mut(), due)
            && last.own == own
            && last.since.elapsed() < TRUSTED_FOR
            // A repository inside this one is one entry, whatever changes in it.
            && !self.workdir().join(".gitmodules").exists()
        {
            match self.status_of(&last.status, paths) {
                Ok(status) => {
                    last.status = status.clone();
                    return Ok(status);
                }
                Err(e) => tracing::warn!("looking at a few files failed, looking at all: {e}"),
            }
        }
        *seen = None;
        let since = Instant::now();
        let status = self.status()?;
        // Another branch has other files.
        let own = if head.as_ref() == Some(&status.head) {
            own
        } else {
            self.own_files(Some(&status.head))
        };
        *seen = Some(Seen {
            status: status.clone(),
            own,
            since,
        });
        Ok(status)
    }

    /// How the files are in which git keeps what a status depends on.
    fn own_files(&self, head: Option<&Head>) -> Vec<Option<(SystemTime, u64)>> {
        let (own, shared) = (self.git_dir(), self.shared_dir());
        let mut files: Vec<PathBuf> = ["index", "HEAD", "logs/HEAD", "MERGE_HEAD"]
            .map(|f| own.join(f))
            .into();
        files.extend(
            ["config", "packed-refs", "FETCH_HEAD", "info/exclude"].map(|f| shared.join(f)),
        );
        if let Some(Head::Branch(b) | Head::Unborn(b)) = head {
            files.push(shared.join("refs/heads").join(b));
            files.push(shared.join("refs/remotes/origin").join(b));
        }
        let about = |f: PathBuf| {
            let m = f.symlink_metadata().ok()?;
            Some((m.modified().ok()?, m.len()))
        };
        files.into_iter().map(about).collect()
    }

    fn status_of(&self, last: &Status, paths: &BTreeSet<String>) -> Result<Status> {
        // Of these the files say something new. What is staged is as it was.
        let below = |path: &str, p: &String| {
            let rest = path.strip_prefix(p.as_str());
            rest.is_some_and(|r| r.is_empty() || r.starts_with('/'))
        };
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
        for e in &last.entries {
            let mut e = e.clone();
            if paths.iter().any(|p| below(&e.path, p)) {
                e.unstaged = None;
            }
            if e.staged.is_some() || e.unstaged.is_some() || e.conflict.is_some() {
                entries.insert(e.path.clone(), e);
            }
        }
        let mut files = paths.iter().filter(|p| *p != Due::GIT).peekable();
        // Without any, git would take it for all.
        if files.peek().is_some() {
            let only = files.map(|p| format!(":(top,literal){p}").into());
            let iter = self
                .local()
                .status(gix::progress::Discard)
                .map_err(GitError::gix)?
                .untracked_files(gix::status::UntrackedFiles::Files)
                .into_index_worktree_iter(only)
                .map_err(GitError::gix)?;
            for item in iter {
                in_folder(&mut entries, &item.map_err(GitError::gix)?);
            }
            settle(&mut entries);
        }
        let mut status = Status {
            entries: entries.into_values().collect(),
            operation: self.operation(),
            ..last.clone()
        };
        if let Head::Branch(b) = &last.head
            && paths.contains(Due::GIT)
        {
            (status.upstream, status.ahead, status.behind) = self.tracking(b);
        }
        status.merging = self.merging(&status);
        Ok(status)
    }

    /// Status via gitoxide, falling back to `git status` if gitoxide fails on something
    /// (an index extension it does not know, say).
    pub fn status(&self) -> Result<Status> {
        match self.status_gix() {
            Ok(s) => Ok(s),
            // The CLI would run what the repository's settings name.
            Err(e) if !self.cli().trusted() => Err(e),
            Err(e) => {
                tracing::warn!("gix status failed, using the git CLI: {e}");
                self.status_cli()
            }
        }
    }

    pub fn status_cli(&self) -> Result<Status> {
        let out = self.cli().run_bytes(
            [
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--untracked-files=all",
            ],
            None,
        )?;
        let mut status = parse_porcelain_v2(&String::from_utf8_lossy(&out));
        status.operation = self.operation();
        status.merging = self.merging(&status);
        Ok(status)
    }

    fn status_gix(&self) -> Result<Status> {
        let repo = self.local();
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
        let iter = repo
            .status(gix::progress::Discard)
            .map_err(GitError::gix)?
            .untracked_files(gix::status::UntrackedFiles::Files)
            .into_iter(None)
            .map_err(GitError::gix)?;
        for item in iter {
            let item = item.map_err(GitError::gix)?;
            match item {
                gix::status::Item::TreeIndex(change) => {
                    use gix::diff::index::Change as C;
                    let (path, kind) = match &change {
                        C::Addition { location, .. } => (location.to_string(), Change::Added),
                        C::Deletion { location, .. } => (location.to_string(), Change::Deleted),
                        C::Modification { location, .. } => {
                            (location.to_string(), Change::Modified)
                        }
                        C::Rewrite {
                            source_location,
                            location,
                            ..
                        } => (
                            location.to_string(),
                            Change::Renamed {
                                from: source_location.to_string(),
                            },
                        ),
                    };
                    upsert(&mut entries, path).staged = Some(kind);
                }
                gix::status::Item::IndexWorktree(item) => in_folder(&mut entries, &item),
            }
        }
        settle(&mut entries);

        let head = match repo.head_name().map_err(GitError::gix)? {
            Some(name) => {
                let short = name.shorten().to_string();
                if repo.head_id().is_ok() {
                    Head::Branch(short)
                } else {
                    Head::Unborn(short)
                }
            }
            None => {
                let id = repo.head_id().map_err(GitError::gix)?.to_string();
                Head::Detached(hefest_core::model::git::short(&id).to_string())
            }
        };
        let (upstream, ahead, behind) = match &head {
            Head::Branch(b) => self.tracking(b),
            _ => (None, 0, 0),
        };
        let mut status = Status {
            head,
            upstream,
            ahead,
            behind,
            operation: self.operation(),
            merging: None,
            entries: entries.into_values().collect(),
        };
        status.merging = self.merging(&status);
        Ok(status)
    }

    /// Upstream name and ahead/behind counts of a local branch (one git call).
    fn tracking(&self, branch: &str) -> (Option<String>, u32, u32) {
        let out = self.cli().run([
            "for-each-ref",
            "--format=%(upstream:short)%00%(upstream:track,nobracket)",
            &format!("refs/heads/{branch}"),
        ]);
        let Ok(out) = out else {
            return (None, 0, 0);
        };
        let line = out.lines().next().unwrap_or("");
        let (up, track) = line.split_once('\0').unwrap_or((line, ""));
        if up.is_empty() {
            return (None, 0, 0);
        }
        let (ahead, behind) = parse_track(track);
        (Some(up.to_string()), ahead, behind)
    }

    /// A merge, rebase, cherry-pick, revert or bisect in progress.
    pub fn operation(&self) -> Option<Operation> {
        let g = self.git_dir();
        if g.join("rebase-merge").is_dir() || g.join("rebase-apply").is_dir() {
            Some(Operation::Rebase)
        } else if g.join("MERGE_HEAD").exists() {
            Some(Operation::Merge)
        } else if g.join("CHERRY_PICK_HEAD").exists() {
            Some(Operation::CherryPick)
        } else if g.join("REVERT_HEAD").exists() {
            Some(Operation::Revert)
        } else if g.join("BISECT_LOG").exists() {
            Some(Operation::Bisect)
        } else {
            None
        }
    }
}

/// A file that is not as the index has it.
fn in_folder(entries: &mut BTreeMap<String, Entry>, item: &gix::status::index_worktree::Item) {
    use gix::status::index_worktree::iter::Summary;
    let Some(summary) = item.summary() else {
        return;
    };
    let e = upsert(entries, item.rela_path().to_string());
    match summary {
        Summary::Removed => e.unstaged = Some(Change::Deleted),
        Summary::Added => e.unstaged = Some(Change::Untracked),
        Summary::Modified => e.unstaged = Some(Change::Modified),
        Summary::TypeChange => e.unstaged = Some(Change::TypeChange),
        Summary::Renamed | Summary::Copied => e.unstaged = Some(Change::Untracked),
        Summary::IntentToAdd => e.unstaged = Some(Change::Added),
        Summary::Conflict => e.conflict = Some(clash(item)),
    }
}

fn clash(item: &gix::status::index_worktree::Item) -> Clash {
    use gix::status::plumbing::index_as_worktree::{Conflict, EntryStatus};
    let gix::status::index_worktree::Item::Modification {
        status: EntryStatus::Conflict { summary, .. },
        ..
    } = item
    else {
        return Clash::BothChanged;
    };
    match summary {
        Conflict::BothDeleted => Clash::BothDeleted,
        Conflict::AddedByUs => Clash::OnlyOurs,
        Conflict::AddedByThem => Clash::OnlyTheirs,
        Conflict::DeletedByUs => Clash::OursDeleted,
        Conflict::DeletedByThem => Clash::TheirsDeleted,
        Conflict::BothAdded => Clash::BothAdded,
        Conflict::BothModified => Clash::BothChanged,
    }
}

/// A path in conflict also shows up as staged; it is just a conflict.
fn settle(entries: &mut BTreeMap<String, Entry>) {
    for e in entries.values_mut().filter(|e| e.conflict.is_some()) {
        e.staged = None;
        e.unstaged = None;
    }
}

fn upsert(entries: &mut BTreeMap<String, Entry>, path: String) -> &mut Entry {
    entries.entry(path.clone()).or_insert_with(|| Entry {
        path,
        staged: None,
        unstaged: None,
        conflict: None,
    })
}

/// `ahead 2, behind 1` / `ahead 3` / `gone` / `` into counts.
fn parse_track(track: &str) -> (u32, u32) {
    let mut ahead = 0;
    let mut behind = 0;
    for part in track.split(',') {
        let mut words = part.split_whitespace();
        match (words.next(), words.next().and_then(|n| n.parse().ok())) {
            (Some("ahead"), Some(n)) => ahead = n,
            (Some("behind"), Some(n)) => behind = n,
            _ => {}
        }
    }
    (ahead, behind)
}

/// Parses `git status --porcelain=v2 -z --branch` output.
pub fn parse_porcelain_v2(out: &str) -> Status {
    let mut status = Status {
        head: Head::Detached(String::new()),
        upstream: None,
        ahead: 0,
        behind: 0,
        operation: None,
        merging: None,
        entries: Vec::new(),
    };
    let mut oid = String::new();
    let mut head_name = String::new();
    let mut records = out.split('\0').filter(|r| !r.is_empty());
    let change = |c: u8| match c {
        b'A' => Some(Change::Added),
        b'M' => Some(Change::Modified),
        b'D' => Some(Change::Deleted),
        b'T' => Some(Change::TypeChange),
        b'R' | b'C' => Some(Change::Added),
        _ => None,
    };
    while let Some(rec) = records.next() {
        if let Some(h) = rec.strip_prefix("# ") {
            if let Some(v) = h.strip_prefix("branch.oid ") {
                oid = v.to_string();
            } else if let Some(v) = h.strip_prefix("branch.head ") {
                head_name = v.to_string();
            } else if let Some(v) = h.strip_prefix("branch.upstream ") {
                status.upstream = Some(v.to_string());
            } else if let Some(v) = h.strip_prefix("branch.ab ") {
                let mut it = v.split_whitespace();
                status.ahead = it
                    .next()
                    .and_then(|a| a.trim_start_matches('+').parse().ok())
                    .unwrap_or(0);
                status.behind = it
                    .next()
                    .and_then(|b| b.trim_start_matches('-').parse().ok())
                    .unwrap_or(0);
            }
            continue;
        }
        let fields: Vec<&str> = rec.splitn(11, ' ').collect();
        match rec.as_bytes().first() {
            Some(b'1') if fields.len() >= 9 => {
                let xy = fields[1].as_bytes();
                status.entries.push(Entry {
                    // The path is the rest of the record and may contain spaces.
                    path: rec.splitn(9, ' ').nth(8).unwrap_or("").to_string(),
                    staged: change(xy[0]),
                    unstaged: change(xy[1]),
                    conflict: None,
                });
            }
            Some(b'2') if fields.len() >= 10 => {
                let xy = fields[1].as_bytes();
                let path = rec.splitn(10, ' ').nth(9).unwrap_or("").to_string();
                // The original path follows as its own NUL-separated record.
                let from = records.next().unwrap_or("").to_string();
                let staged = match xy[0] {
                    b'R' | b'C' => Some(Change::Renamed { from }),
                    c => change(c),
                };
                status.entries.push(Entry {
                    path,
                    staged,
                    unstaged: change(xy[1]),
                    conflict: None,
                });
            }
            Some(b'u') => {
                let path = rec.splitn(11, ' ').nth(10).unwrap_or("").to_string();
                status.entries.push(Entry {
                    path,
                    staged: None,
                    unstaged: None,
                    conflict: Some(match fields[1] {
                        "DD" => Clash::BothDeleted,
                        "AU" => Clash::OnlyOurs,
                        "UA" => Clash::OnlyTheirs,
                        "DU" => Clash::OursDeleted,
                        "UD" => Clash::TheirsDeleted,
                        "AA" => Clash::BothAdded,
                        _ => Clash::BothChanged,
                    }),
                });
            }
            Some(b'?') => status.entries.push(Entry {
                path: rec[2..].to_string(),
                staged: None,
                unstaged: Some(Change::Untracked),
                conflict: None,
            }),
            _ => {}
        }
    }
    status.head = if head_name == "(detached)" {
        Head::Detached(hefest_core::model::git::short(&oid).to_string())
    } else if oid == "(initial)" {
        Head::Unborn(head_name)
    } else {
        Head::Branch(head_name)
    };
    status.entries.sort_by(|a, b| a.path.cmp(&b.path));
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_v2_parsing() {
        let out = "# branch.oid 1234567890abcdef\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 M. N... 100644 100644 100644 aaa bbb src/a.rs\0\
1 .M N... 100644 100644 100644 aaa bbb with space.txt\0\
2 R. N... 100644 100644 100644 aaa bbb R100 new.rs\0old.rs\0\
u UU N... 100644 100644 100644 100644 a b c conflicted.rs\0\
? untracked.txt\0";
        let s = parse_porcelain_v2(out);
        assert_eq!(s.head, Head::Branch("main".into()));
        assert_eq!(
            (s.upstream.as_deref(), s.ahead, s.behind),
            (Some("origin/main"), 2, 1)
        );
        let get = |p: &str| s.entries.iter().find(|e| e.path == p).unwrap().clone();
        assert_eq!(get("src/a.rs").staged, Some(Change::Modified));
        assert_eq!(get("with space.txt").unstaged, Some(Change::Modified));
        assert_eq!(
            get("new.rs").staged,
            Some(Change::Renamed {
                from: "old.rs".into()
            })
        );
        assert_eq!(get("conflicted.rs").conflict, Some(Clash::BothChanged));
        assert_eq!(get("untracked.txt").unstaged, Some(Change::Untracked));
        assert_eq!(s.staged().count(), 2);
        assert_eq!(s.unstaged().count(), 1);
        assert_eq!(s.untracked().count(), 1);
        assert_eq!(s.conflicts().count(), 1);
    }

    #[test]
    fn track_and_detached() {
        assert_eq!(parse_track("ahead 3, behind 4"), (3, 4));
        assert_eq!(parse_track("gone"), (0, 0));
        let s = parse_porcelain_v2("# branch.oid abcdef1234\0# branch.head (detached)\0");
        assert_eq!(s.head, Head::Detached("abcdef1".into()));
        let s = parse_porcelain_v2("# branch.oid (initial)\0# branch.head main\0");
        assert_eq!(s.head, Head::Unborn("main".into()));
    }
}
