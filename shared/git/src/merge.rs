//! Two versions that are put together: what they are called, their files in conflict, and going
//! on with it or stopping it.

use std::path::Path;

use gix::index::entry::Stage;
use hefest_core::model::git::{Clash, InConflict, Merging, Operation, Status, Taken, short};

use crate::{GitError, Repo, Result, Version};

/// Of what git wrote down about an operation: a message, a name, a number.
const MOST: u64 = 1024 * 1024;

/// How going on with an operation went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Went {
    Done,
    /// The next commit has conflicts, too.
    On,
}

impl Repo {
    fn git_text(&self, name: &str) -> Option<String> {
        let file = self.git_dir().join(name);
        // The folder may come from someone else: no link out of it, and nothing endless.
        if hefest_sys::files::leaves(self.git_dir(), &file) {
            return None;
        }
        let text = hefest_sys::files::read_text(&file, MOST).ok()?;
        Some(text.trim_end().to_string())
    }

    /// What is being put together, if anything is.
    pub(crate) fn merging(&self, status: &Status) -> Option<Merging> {
        let conflicts = status.conflicts().next().is_some();
        let operation = status.operation.filter(|o| *o != Operation::Bisect);
        if operation.is_none() && !conflicts {
            return None;
        }
        let mut m = Merging {
            ours: status.head.label(),
            roles: ["your branch", "comes in"],
            ..Merging::default()
        };
        let commit = |file: &str| self.git_text(file).map(|id| self.commit_label(&id));
        match operation {
            Some(Operation::Merge) => {
                let said = self.git_text("MERGE_MSG");
                let named = said.as_deref().and_then(merged_branch).map(String::from);
                let other = || Some(short(&self.git_text("MERGE_HEAD")?).to_string());
                m.theirs = named.or_else(other).unwrap_or_default();
            }
            Some(Operation::Rebase) => {
                let read = |f: &str| {
                    let all = ["rebase-merge", "rebase-apply"].into_iter();
                    let mut all = all.filter_map(|d| self.git_text(&format!("{d}/{f}")));
                    all.next()
                };
                let onto = read("onto");
                let named = onto.as_deref().and_then(|id| self.branch_at(id));
                m.ours = named
                    .or_else(|| Some(short(onto.as_deref()?).to_string()))
                    .unwrap_or(m.ours);
                let head = read("head-name").unwrap_or_default();
                let head = head.strip_prefix("refs/heads/").map(String::from);
                m.theirs = head.unwrap_or_else(|| "your commits".into());
                let number = |f: &str| read(f)?.trim().parse().ok();
                let step = number("msgnum").or_else(|| number("next"));
                m.roles = ["the new base", "your commit"];
                m.step = step.zip(number("end").or_else(|| number("last")));
            }
            Some(Operation::CherryPick) => {
                m.theirs = commit("CHERRY_PICK_HEAD").unwrap_or_default();
            }
            Some(Operation::Revert) => {
                let what = commit("REVERT_HEAD").unwrap_or_default();
                m.theirs = format!("without {what}");
            }
            Some(Operation::Bisect) | None => m.theirs = "the stash".into(),
        }
        if m.theirs.is_empty() {
            m.theirs = "the other side".into();
        }
        m.resolved = self.was_in_conflict();
        m.resolved.retain(|p| status.clash(p).is_none());
        Some(m)
    }

    /// `1a2b3c4 Its first line`.
    fn commit_label(&self, id: &str) -> String {
        let repo = self.local();
        let title = || {
            let id = gix::ObjectId::from_hex(id.as_bytes()).ok()?;
            let commit = repo.find_commit(id).ok()?;
            let message = commit.message_raw().ok()?;
            let text = String::from_utf8_lossy(message);
            text.lines().next().map(|l| l.trim().to_string())
        };
        match title() {
            Some(t) if !t.is_empty() => format!("{} {t}", short(id)),
            _ => short(id).to_string(),
        }
    }

    /// A branch whose last commit this is.
    fn branch_at(&self, id: &str) -> Option<String> {
        let points = format!("--points-at={id}");
        let args = [
            "for-each-ref",
            "--format=%(refname:short)",
            &points,
            "refs/heads",
            "refs/remotes",
        ];
        let out = self.cli().run(args).ok()?;
        out.lines().next().map(String::from)
    }

    /// Files that had conflicts, which git remembers until the commit.
    fn was_in_conflict(&self) -> Vec<String> {
        let args = ["ls-files", "--resolve-undo", "-z", "--full-name", ":/"];
        let out = self.cli().run(args).unwrap_or_default();
        let paths = out.split('\0').filter_map(|l| l.split_once('\t'));
        let mut paths: Vec<String> = paths.map(|(_, p)| p.to_string()).collect();
        paths.dedup();
        paths
    }

    fn stage_of(&self, rel: &str, stage: Stage) -> Result<Option<Vec<u8>>> {
        let repo = self.local();
        let index = repo.index_or_empty().map_err(GitError::gix)?;
        let Some(entry) = index.entry_by_path_and_stage(rel.into(), stage) else {
            return Ok(None);
        };
        let blob = repo.find_object(entry.id).map_err(GitError::gix)?;
        Ok(Some(blob.data.clone()))
    }

    /// A file in conflict and its versions. None: it is not in conflict any more.
    pub fn in_conflict(&self, rel: &str) -> Result<Option<InConflict>> {
        let status = self.status()?;
        let (Some(clash), Some(names)) = (status.clash(rel), status.merging.clone()) else {
            return Ok(None);
        };
        let mut binary = false;
        let mut text = |bytes: Option<Vec<u8>>| {
            let bytes = bytes?;
            if hefest_diff::is_binary(&bytes) {
                binary = true;
                return None;
            }
            match String::from_utf8(bytes) {
                Ok(t) => Some(t),
                // Saving it would lose what is not UTF-8.
                Err(_) => {
                    binary = true;
                    None
                }
            }
        };
        let base = text(self.stage_of(rel, Stage::Base)?);
        let ours = text(self.stage_of(rel, Stage::Ours)?);
        let theirs = text(self.stage_of(rel, Stage::Theirs)?);
        let now = text(self.read(rel, Version::Worktree)?);
        Ok(Some(InConflict {
            path: rel.to_string(),
            clash,
            names,
            text: now,
            base,
            ours,
            theirs,
            binary,
        }))
    }

    /// Writes what comes of a file, and has it resolved. Where git may not do that, nothing is
    /// written: what was decided is not lost.
    pub fn resolve(&self, rel: &str, text: &str) -> Result<()> {
        self.cli().allowed(&["add".into()])?;
        self.write_file(rel, text)?;
        self.mark_resolved(&[rel])
    }

    /// Resolves a file by taking one side of it as a whole, which may be that it is deleted.
    pub fn take(&self, rel: &str, side: Taken) -> Result<()> {
        let Some(clash) = self.status()?.clash(rel) else {
            return Err(GitError::Failed(format!("{rel} is not in conflict")));
        };
        if !clash.has(side) {
            return self.pathspec(&["rm", "-q", "-f"], rel);
        }
        // With only one version left there is nothing to choose, and it may be edited already.
        if clash.both() || !exists(&self.abs(rel)) {
            let which = match side {
                Taken::Ours => "--ours",
                Taken::Theirs => "--theirs",
            };
            self.cli()
                .run(["--literal-pathspecs", "checkout", which, "--", rel])?;
        }
        self.mark_resolved(&[rel])
    }

    /// Brings the conflicts of a resolved file back, as they were in the beginning.
    pub fn unresolve(&self, rel: &str) -> Result<()> {
        // Together in the folder's file, where both sides have one.
        // It may only be edited, and not staged yet.
        if self.status()?.clash(rel).is_none() {
            self.cli().run(["update-index", "--unresolve", "--", rel])?;
        }
        let clash = self.status()?.clash(rel);
        if clash.is_some_and(Clash::both) {
            self.cli()
                .run(["--literal-pathspecs", "checkout", "--merge", "--", rel])?;
        } else if let Some(side) = [Taken::Ours, Taken::Theirs]
            .into_iter()
            .find(|s| clash.is_some_and(|c| c.has(*s)))
            .filter(|_| !exists(&self.abs(rel)))
        {
            let which = match side {
                Taken::Ours => "--ours",
                Taken::Theirs => "--theirs",
            };
            self.cli()
                .run(["--literal-pathspecs", "checkout", which, "--", rel])?;
        }
        Ok(())
    }

    fn pathspec(&self, args: &[&str], rel: &str) -> Result<()> {
        let mut all = vec!["--literal-pathspecs"];
        all.extend_from_slice(args);
        all.extend(["--", rel]);
        self.cli().run(all).map(drop)
    }

    /// The message git has ready for what is being put together.
    pub fn prepared_message(&self) -> Option<String> {
        let text = self.git_text("MERGE_MSG")?;
        let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        let text = lines.join("\n").trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// Goes on once all conflicts are resolved. A merge is committed instead.
    pub fn go_on(&self, operation: Operation) -> Result<Went> {
        match operation {
            Operation::Merge => self
                .cli()
                .run(["commit", "--no-edit", "--cleanup=strip"])
                .map(|_| Went::Done),
            _ => self.step(operation, "--continue"),
        }
    }

    /// Leaves out the commit that does not fit, and goes on.
    pub fn leave_out(&self, operation: Operation) -> Result<Went> {
        self.step(operation, "--skip")
    }

    fn step(&self, operation: Operation, how: &str) -> Result<Went> {
        let went = self.cli().run([operation.name(), how]);
        match went {
            Ok(_) => Ok(Went::Done),
            // Git fails when it stops, also where it only stops for the next conflict.
            Err(e) => match self.status() {
                Ok(s) if s.operation.is_some() && s.conflicts().next().is_some() => Ok(Went::On),
                _ => Err(e),
            },
        }
    }

    /// Stops it: everything is as it was before.
    pub fn give_up(&self, operation: Operation) -> Result<()> {
        let args = [operation.name(), "--abort"];
        self.cli().run(args).map(drop)
    }
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// `guest-orders` in `Merge branch 'guest-orders'`.
fn merged_branch(message: &str) -> Option<&str> {
    let line = message.lines().next()?.strip_prefix("Merge ")?;
    let (_, rest) = line.split_once('\'')?;
    let (name, _) = rest.split_once('\'')?;
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_says_which_branch_it_is() {
        let of = |m| merged_branch(m);
        assert_eq!(
            of("Merge branch 'guest-orders'\n\n# x"),
            Some("guest-orders")
        );
        let remote = "Merge remote-tracking branch 'origin/main' into dev";
        assert_eq!(of(remote), Some("origin/main"));
        assert_eq!(of("Merge commit '1a2b3c4'"), Some("1a2b3c4"));
        assert_eq!(of("Fix 'it'"), None);
    }
}
