//! Integration tests against real temporary repositories (requires `git` on PATH).
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use hefest_core::model::git::{Change, Head, PickedLine, Side};
use hefest_git::{Due, Repo, Version};

struct TestRepo {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

impl TestRepo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        git_in(&root, &["init", "-q", "-b", "main"]);
        git_in(&root, &["config", "user.email", "t@example.com"]);
        git_in(&root, &["config", "user.name", "Tester"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        // Git for Windows turns it on.
        git_in(&root, &["config", "core.autocrlf", "false"]);
        Self { _dir: dir, root }
    }
    fn git(&self, args: &[&str]) -> String {
        git_in(&self.root, args)
    }
    fn write(&self, rel: &str, text: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }
    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", msg]);
    }
    fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap().unwrap()
    }
}

fn picked(
    view: &hefest_core::model::git::FileDiffView,
    pred: impl Fn(&hefest_diff::DiffLine) -> bool,
) -> Vec<PickedLine> {
    view.diff
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .filter(|l| l.kind != hefest_diff::LineKind::Context && pred(l))
        .map(|l| PickedLine {
            added: l.kind == hefest_diff::LineKind::Added,
            line: if l.kind == hefest_diff::LineKind::Added {
                l.new.unwrap()
            } else {
                l.old.unwrap()
            },
            text: l.text().to_string(),
        })
        .collect()
}

#[test]
fn no_repository_is_none() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Repo::discover(dir.path()).unwrap().is_none());
}

#[test]
fn gix_status_matches_git_status() {
    let t = TestRepo::new();
    let r = t.repo();
    // Unborn branch with untracked files.
    t.write("a.txt", "a\n");
    t.write("dir/b.txt", "b\n");
    let s = r.status().unwrap();
    assert_eq!(s.head, Head::Unborn("main".into()));
    assert_eq!(s, r.status_cli().unwrap());
    assert_eq!(s.untracked().count(), 2);

    t.commit_all("init");
    t.write("a.txt", "a2\n"); // unstaged modify
    t.write("dir/b.txt", "b2\n");
    t.git(&["add", "dir/b.txt"]); // staged modify
    t.write("dir/b.txt", "b3\n"); // and unstaged on top
    t.write("new.txt", "n\n");
    t.git(&["add", "new.txt"]); // staged add
    t.write("dir/sub/u.txt", "u\n"); // untracked in a new dir
    t.write("with space.txt", "s\n");
    let s = r.status().unwrap();
    assert_eq!(s.head, Head::Branch("main".into()));
    let cli = r.status_cli().unwrap();
    assert_eq!(s.entries, cli.entries, "gix and git disagree");
    let get = |p: &str| s.entries.iter().find(|e| e.path == p).unwrap();
    assert_eq!(get("a.txt").unstaged, Some(Change::Modified));
    assert_eq!(get("dir/b.txt").staged, Some(Change::Modified));
    assert_eq!(get("dir/b.txt").unstaged, Some(Change::Modified));
    assert_eq!(get("new.txt").staged, Some(Change::Added));
    assert_eq!(get("dir/sub/u.txt").unstaged, Some(Change::Untracked));

    // Deletions, staged and not.
    t.commit_all("second");
    std::fs::remove_file(t.root.join("a.txt")).unwrap();
    t.git(&["rm", "-q", "new.txt"]);
    let s = r.status().unwrap();
    assert_eq!(s.entries, r.status_cli().unwrap().entries);
    assert!(
        s.entries
            .iter()
            .any(|e| e.path == "a.txt" && e.unstaged == Some(Change::Deleted))
    );
    assert!(
        s.entries
            .iter()
            .any(|e| e.path == "new.txt" && e.staged == Some(Change::Deleted))
    );
}

#[test]
fn conflicts_and_operation() {
    let t = TestRepo::new();
    t.write("f.txt", "base\n");
    t.commit_all("base");
    t.git(&["switch", "-q", "-c", "other"]);
    t.write("f.txt", "theirs\n");
    t.commit_all("theirs");
    t.git(&["switch", "-q", "main"]);
    t.write("f.txt", "ours\n");
    t.commit_all("ours");
    let out = Command::new("git")
        .arg("-C")
        .arg(&t.root)
        .args(["merge", "other"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "merge should conflict");
    let r = t.repo();
    let s = r.status().unwrap();
    assert_eq!(s.operation, Some(hefest_core::model::git::Operation::Merge));
    assert_eq!(
        s.conflicts().map(|e| e.path.as_str()).collect::<Vec<_>>(),
        vec!["f.txt"]
    );
    assert_eq!(s.entries, r.status_cli().unwrap().entries);
    // Resolve with "both" and mark resolved.
    let text = t.read("f.txt");
    let segs = hefest_diff::parse_conflicts(&text).unwrap();
    t.write(
        "f.txt",
        &hefest_diff::resolve(&segs, &[hefest_diff::Resolution::Both]),
    );
    r.mark_resolved(&["f.txt"]).unwrap();
    assert_eq!(t.read("f.txt"), "ours\ntheirs\n");
    assert_eq!(r.status().unwrap().conflicts().count(), 0);
    r.commit("Merge other", false).unwrap();
    assert_eq!(r.status().unwrap().operation, None);
}

#[test]
fn reads_versions_and_diffs_sides() {
    let t = TestRepo::new();
    t.write("f.txt", "1\n2\n3\n");
    t.commit_all("init");
    t.write("f.txt", "1\ntwo\n3\n");
    t.git(&["add", "f.txt"]);
    t.write("f.txt", "1\ntwo\n3\nfour\n");
    let r = t.repo();
    assert_eq!(
        r.read("f.txt", Version::Head).unwrap().unwrap(),
        b"1\n2\n3\n"
    );
    assert_eq!(
        r.read("f.txt", Version::Index).unwrap().unwrap(),
        b"1\ntwo\n3\n"
    );
    assert!(r.read("missing", Version::Head).unwrap().is_none());
    let staged = r.diff_file("f.txt", Side::Staged, 3).unwrap();
    assert_eq!((staged.diff.added, staged.diff.removed), (1, 1));
    let unstaged = r.diff_file("f.txt", Side::Unstaged, 3).unwrap();
    assert_eq!((unstaged.diff.added, unstaged.diff.removed), (1, 0));
    t.write("bin.dat", "a\0b");
    assert!(r.diff_file("bin.dat", Side::Unstaged, 3).unwrap().binary);
}

#[test]
fn stage_unstage_and_discard_single_lines() {
    let t = TestRepo::new();
    let base: String = (1..=12).map(|i| format!("line {i}\n")).collect();
    t.write("f.txt", &base);
    t.commit_all("init");
    let edited = base
        .replace("line 2\n", "line TWO\n")
        .replace("line 11\n", "line 11\ninserted\n");
    t.write("f.txt", &edited);
    let r = t.repo();

    // Stage only the inserted line.
    let view = r.diff_file("f.txt", Side::Unstaged, 3).unwrap();
    r.stage_lines("f.txt", &picked(&view, |l| l.text() == "inserted"))
        .unwrap();
    let staged = t.git(&["diff", "--cached"]);
    assert!(
        staged.contains("+inserted") && !staged.contains("TWO"),
        "{staged}"
    );
    assert!(t.git(&["diff"]).contains("+line TWO"));

    // Unstage it again by line.
    let view = r.diff_file("f.txt", Side::Staged, 3).unwrap();
    r.unstage_lines("f.txt", &picked(&view, |_| true)).unwrap();
    assert_eq!(t.git(&["diff", "--cached"]), "");

    // Discard only the "TWO" change in the work tree; "inserted" stays. A link planted in the
    // repository by the temporary file's old name leads nowhere.
    #[cfg(unix)]
    {
        t.write(".git/victim", "precious");
        let planted = t.root.join(".f.txt.hefest-tmp");
        std::os::unix::fs::symlink(".git/victim", planted).unwrap();
    }
    let view = r.diff_file("f.txt", Side::Unstaged, 3).unwrap();
    r.discard_lines(
        "f.txt",
        &picked(&view, |l| l.text().contains("TWO") || l.text() == "line 2"),
    )
    .unwrap();
    assert_eq!(
        t.read("f.txt"),
        base.replace("line 11\n", "line 11\ninserted\n")
    );
    #[cfg(unix)]
    assert_eq!(t.read(".git/victim"), "precious");

    // A stale pick (text no longer matches) changes nothing.
    let stale = vec![PickedLine {
        added: true,
        line: 12,
        text: "something else".into(),
    }];
    r.stage_lines("f.txt", &stale).unwrap();
    assert_eq!(t.git(&["diff", "--cached"]), "");
}

#[test]
fn partial_staging_with_autocrlf_keeps_lf_in_the_index() {
    let t = TestRepo::new();
    t.git(&["config", "core.autocrlf", "true"]);
    t.write("f.txt", "a\r\nb\r\nc\r\n");
    t.commit_all("init"); // index stores LF
    t.write("f.txt", "a\r\nB\r\nc\r\nd\r\n");
    let r = t.repo();
    let view = r.diff_file("f.txt", Side::Unstaged, 3).unwrap();
    assert!(view.crlf_worktree);
    assert_eq!(
        (view.diff.added, view.diff.removed),
        (2, 1),
        "line endings are not changes"
    );
    r.stage_lines("f.txt", &picked(&view, |l| l.text() == "d"))
        .unwrap();
    let index = r.read("f.txt", Version::Index).unwrap().unwrap();
    assert_eq!(index, b"a\nb\nc\nd\n");
    r.discard_lines(
        "f.txt",
        &picked(&r.diff_file("f.txt", Side::Unstaged, 3).unwrap(), |_| true),
    )
    .unwrap();
    assert_eq!(
        t.read("f.txt"),
        "a\r\nb\r\nc\r\nd\r\n",
        "CRLF kept on discard"
    );
}

#[test]
fn whole_file_ops_commit_and_amend() {
    let t = TestRepo::new();
    let r = t.repo();
    t.write("a.txt", "a\n");
    t.write("b c.txt", "b\n");
    r.stage(&["a.txt", "b c.txt"]).unwrap();
    assert_eq!(r.status().unwrap().staged().count(), 2);
    r.unstage(&["b c.txt"]).unwrap(); // unborn branch: rm --cached
    assert_eq!(r.status().unwrap().staged().count(), 1);
    let info = r.commit("First\n\nBody text", false).unwrap();
    assert_eq!(info.summary, "First");
    assert_eq!(r.head_message().unwrap().unwrap(), "First\n\nBody text");
    r.stage_all().unwrap();
    let info = r.commit("First, amended", true).unwrap();
    assert_eq!(info.summary, "First, amended");
    assert_eq!(t.git(&["rev-list", "--count", "HEAD"]).trim(), "1");
    // Discard: tracked file restored, untracked file deleted.
    t.write("a.txt", "changed\n");
    t.write("junk.txt", "junk\n");
    r.discard(&["a.txt", "junk.txt"]).unwrap();
    assert_eq!(t.read("a.txt"), "a\n");
    assert!(!t.root.join("junk.txt").exists());
    assert!(r.status().unwrap().is_clean());
    // Nothing to commit is an error with git's message.
    let err = r.commit("empty", false).unwrap_err().to_string();
    assert!(err.contains("nothing to commit"), "{err}");
}

#[test]
fn branches_stash_log_show_blame() {
    let t = TestRepo::new();
    let r = t.repo();
    t.write("f.txt", "one\n");
    t.commit_all("one");
    r.create_branch("feature").unwrap();
    t.write("f.txt", "one\ntwo\n");
    t.commit_all("two");
    let branches = r.branches().unwrap();
    assert!(branches.iter().any(|b| b.name == "feature" && b.head));
    r.switch("main", false).unwrap();
    assert_eq!(r.status().unwrap().head, Head::Branch("main".into()));
    r.delete_branch("feature", false).unwrap_err(); // not merged
    r.delete_branch("feature", true).unwrap();

    t.write("f.txt", "dirty\n");
    t.write("new.txt", "n\n");
    r.stash_push(Some("wip")).unwrap();
    assert!(r.status().unwrap().is_clean());
    let stashes = r.stashes().unwrap();
    assert_eq!(stashes.len(), 1);
    assert!(stashes[0].message.contains("wip"));
    r.stash_pop(&stashes[0].name).unwrap();
    assert_eq!(t.read("new.txt"), "n\n");
    r.discard(&["f.txt", "new.txt"]).unwrap();

    t.write("f.txt", "one\nthree\n");
    t.commit_all("three");
    let log = r.log(0, 10, false).unwrap();
    assert_eq!(
        log.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>(),
        vec!["three", "one"]
    );
    assert!(log[0].refs.iter().any(|r| r.contains("main")));
    assert_eq!(r.log(1, 10, false).unwrap().len(), 1, "paging");
    let (msg, files) = r.show(&log[0].oid).unwrap();
    assert_eq!(msg, "three");
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].diff.added, files[0].diff.removed), (1, 0));
    // The file as it was then, not as it is now.
    assert_eq!(files[0].text.as_deref(), Some("one\nthree\n"));

    t.write("f.txt", "one\nthree\nuncommitted\n");
    let texts = |side| r.diff_file("f.txt", side, 3).unwrap().text;
    assert_eq!(texts(Side::Unstaged), "one\nthree\nuncommitted\n");
    assert_eq!(texts(Side::Staged), "one\nthree\n");
    let blame = r.blame("f.txt").unwrap();
    assert_eq!(blame.commit, r.head_commit());
    let lines = blame.of(&t.read("f.txt"));
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].summary, "one");
    assert!(lines[2].uncommitted);
    let story = r.story(&lines[1]).unwrap();
    assert_eq!(story.message, "three");
    assert_eq!((story.files, story.added, story.removed), (1, 1, 0));
    let change = [(' ', "one".to_string()), ('+', "three".to_string())];
    assert_eq!(story.change, change);
    assert!(!story.date.is_empty());
    assert!(r.story(&lines[2]).is_err(), "it is in no commit");
    // It follows what is typed, and a file to its new name.
    let lines = blame.of("typed\r\none\r\n");
    assert!(lines[0].uncommitted && lines[1].summary == "one");
    t.git(&["mv", "-f", "f.txt", "g.txt"]);
    assert_eq!(r.blame("g.txt").unwrap(), blame);
    assert_eq!(r.worktrees().unwrap().len(), 1);
}

#[test]
fn push_fetch_pull_and_clone_with_progress() {
    let remote_dir = tempfile::tempdir().unwrap();
    let remote = dunce::canonicalize(remote_dir.path()).unwrap();
    git_in(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let t = TestRepo::new();
    t.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    t.write("f.txt", "1\n");
    t.commit_all("one");
    let r = t.repo();
    let cancel = AtomicBool::new(false);
    // No upstream yet: published to origin and tracked.
    r.push(&cancel, |_| {}).unwrap();
    assert_eq!(r.status().unwrap().upstream.as_deref(), Some("origin/main"));

    // Clone it elsewhere, commit and push from there.
    let other_dir = tempfile::tempdir().unwrap();
    let dest = other_dir
        .path()
        .join(hefest_git::clone_dir_name(remote.to_str().unwrap()));
    let mut lines = 0;
    hefest_git::clone(remote.to_str().unwrap(), &dest, &cancel, |_| lines += 1).unwrap();
    git_in(&dest, &["config", "user.email", "o@example.com"]);
    git_in(&dest, &["config", "user.name", "Other"]);
    std::fs::write(dest.join("f.txt"), "1\n2\n").unwrap();
    git_in(&dest, &["commit", "-qam", "two"]);
    git_in(&dest, &["push", "-q"]);

    r.fetch(&cancel, |_| {}).unwrap();
    let s = r.status().unwrap();
    assert_eq!((s.ahead, s.behind), (0, 1));
    r.pull(&cancel, |_| {}).unwrap();
    assert_eq!(t.read("f.txt"), "1\n2\n");
    let s = r.status().unwrap();
    assert_eq!((s.ahead, s.behind), (0, 0));

    // Errors carry git's message.
    let err = hefest_git::clone(
        "/definitely/not/here",
        &other_dir.path().join("x"),
        &cancel,
        |_| {},
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("does not exist") || err.contains("not appear"),
        "{err}"
    );
}

/// The author of a commit decides its subject, names and message, and nothing else.
#[test]
fn a_commit_cannot_make_up_others() {
    let r = TestRepo::new();
    r.write("a", "1");
    let forged = "--output=planted\u{1f}\u{1f}Ada\u{1f}a@x\u{1f}1700000000\u{1f}\u{1f}Improve";
    r.commit_all(&format!("Fix typo\u{1e}{forged}"));
    let repo = r.repo();
    let log = repo.log(0, 10, true).unwrap();
    assert_eq!(log.len(), 1);
    assert!(log[0].summary.starts_with("Fix typo"));
    assert_eq!(repo.show(&log[0].oid).unwrap().1.len(), 1);
    assert!(repo.show("--output=planted").is_err());
    assert!(!r.root.join("planted").exists());
}

#[cfg(unix)]
#[test]
fn nothing_a_submodule_names_runs_before_it_is_trusted() {
    let lib = TestRepo::new();
    lib.write("f.txt", "one\n");
    lib.write(".gitattributes", "*.txt filter=x diff=x\n");
    lib.commit_all("first");
    let r = TestRepo::new();
    let from = lib.root.display().to_string();
    let local = "protocol.file.allow=always";
    r.git(&["-c", local, "submodule", "--quiet", "add", &from, "sub"]);
    r.commit_all("add");
    r.git(&["-C", "sub", "config", "user.name", "T"]);
    r.git(&["-C", "sub", "config", "user.email", "t@example.com"]);
    r.write("sub/f.txt", "two\n");
    r.git(&["-C", "sub", "commit", "-qam", "second"]);
    r.commit_all("bump");

    let (program, ran) = (r.root.join(".git/planted.sh"), r.root.join(".git/ran"));
    let script = format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat\n", ran.display());
    write_program(&program, &script);
    let program = program.display().to_string();
    r.git(&["config", "diff.submodule", "diff"]);
    for name in [
        "diff.external",
        "diff.x.textconv",
        "filter.x.clean",
        "core.fsmonitor",
    ] {
        r.git(&["-C", "sub", "config", name, &program]);
    }
    let _ = std::fs::remove_file(&ran);
    r.write("sub/f.txt", "three\n");

    for trusted in [false, true] {
        let repo = Repo::discover_as(&r.root, trusted).unwrap().unwrap();
        let log = repo.log(0, 10, true).unwrap();
        let (_, files) = repo.show(&log[0].oid).unwrap();
        assert_eq!(files.len(), 1);
        assert!(!ran.exists(), "{}", std::fs::read_to_string(&ran).unwrap());
    }
    let repo = Repo::discover_as(&r.root, false).unwrap().unwrap();
    repo.status().unwrap();
    let _ = repo.diff_file("sub", Side::Unstaged, 3);
    assert!(!ran.exists(), "{}", std::fs::read_to_string(&ran).unwrap());
}

#[cfg(unix)]
#[test]
fn nothing_a_repository_names_runs_before_it_is_trusted() {
    let r = TestRepo::new();
    r.write("a.txt", "one\n");
    r.write("b.txt", "two\n");
    r.write(".gitattributes", "*.txt filter=x diff=x\n");
    r.commit_all("first");
    let program = r.root.join(".git/planted.sh");
    let ran = r.root.join(".git/ran");
    let script = format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat\n", ran.display());
    write_program(&program, &script);
    let program = program.display().to_string();
    for name in [
        "filter.x.clean",
        "filter.x.smudge",
        "diff.x.textconv",
        "diff.external",
        "core.fsmonitor",
        "core.sshCommand",
        "gpg.program",
    ] {
        r.git(&["config", name, &program]);
    }
    r.git(&["config", "log.showSignature", "true"]);
    std::fs::copy(&program, r.root.join(".git/hooks/pre-commit")).unwrap();
    let _ = std::fs::remove_file(&ran);
    r.write("a.txt", "changed\n");

    let repo = Repo::discover_as(&r.root, false).unwrap().unwrap();
    let status = repo.status().unwrap();
    assert!(status.entries.iter().any(|e| e.path == "a.txt"));
    repo.diff_file("a.txt", Side::Unstaged, 3).unwrap();
    let log = repo.log(0, 10, true).unwrap();
    repo.show(&log[0].oid).unwrap();
    repo.branches().unwrap();
    repo.stashes().unwrap();
    repo.worktrees().unwrap();
    let blame = repo.blame("a.txt").unwrap();
    assert_eq!((blame.text.as_str(), blame.lines.len()), ("one\n", 1));
    assert!(blame.of("changed\n")[0].uncommitted);
    assert!(!repo.cli().refused());
    // What cannot be done without them is refused, and leaves everything as it was.
    r.write("new", "");
    let refused = hefest_git::GitError::Untrusted;
    assert_eq!(repo.stage(&["a.txt"]).unwrap_err(), refused);
    assert_eq!(repo.discard(&["new", "a.txt"]).unwrap_err(), refused);
    assert_eq!(repo.commit("x", false).unwrap_err(), refused);
    let never = AtomicBool::new(false);
    assert_eq!(repo.fetch(&never, |_| {}).unwrap_err(), refused);
    assert_eq!(repo.status_cli().unwrap_err(), refused);
    assert!(repo.cli().refused() && !repo.cli().refused());
    assert!(r.root.join("new").exists() && r.read("a.txt") == "changed\n");
    assert!(!ran.exists(), "{}", std::fs::read_to_string(&ran).unwrap());

    // Trusted, it works as git does.
    let repo = r.repo();
    repo.stage(&["a.txt"]).unwrap();
    assert!(ran.exists());
}

#[test]
fn files_that_were_never_committed_have_lines_of_nobody() {
    let r = TestRepo::new();
    let repo = r.repo();
    r.write("a.txt", "one\ntwo\n");
    for commit in [false, true] {
        if commit {
            r.write("b.txt", "b\n");
            r.git(&["add", "b.txt"]);
            r.git(&["commit", "-q", "-m", "b"]);
        }
        let blame = repo.blame("a.txt").unwrap();
        assert_eq!(blame.commit.is_some(), commit);
        let lines = blame.of(&r.read("a.txt"));
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.uncommitted));
    }
}

/// As with Git for Windows: CRLF in the folder, LF in the repository.
#[test]
fn line_endings_that_git_converts_are_not_changes() {
    let r = TestRepo::new();
    r.git(&["config", "core.autocrlf", "true"]);
    r.write("a.txt", "one\r\ntwo\r\nthree\r\n");
    r.commit_all("first");
    let repo = r.repo();
    assert!(repo.status().unwrap().entries.is_empty());
    r.write("a.txt", "one\r\nTWO\r\nthree\r\n");
    let view = repo.diff_file("a.txt", Side::Unstaged, 3).unwrap();
    assert_eq!(picked(&view, |_| true).len(), 2, "{view:?}");
    // One line of it staged leaves the others as they were.
    repo.stage(&["a.txt"]).unwrap();
    assert_eq!(r.git(&["show", ":a.txt"]), "one\nTWO\nthree\n");
}

/// Writes a program that is run at once. Another process does it: while this one had the file open,
/// a program started by another test would have it too for a moment, and Linux runs no file that
/// somebody may still write to.
#[cfg(unix)]
fn write_program(path: &Path, text: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("/bin/sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = sh.stdin.take().unwrap();
    input.write_all(text.as_bytes()).unwrap();
    drop(input);
    assert!(sh.wait().unwrap().success());
}

/// An agent that answers what `script` prints. Its input and arguments are kept beside it.
#[cfg(unix)]
fn writer(dir: &Path, script: &str) -> hefest_git::Writer {
    let program = dir.join("claude");
    let kept = dir.display();
    let text = format!(
        "#!/bin/sh\ncat > {kept}/input\npwd > {kept}/pwd\necho \"$@\" >> {kept}/args\n{script}\n"
    );
    write_program(&program, &text);
    let config = hefest_core::config::AgentsConfig {
        claude: program.display().to_string(),
        ..Default::default()
    };
    hefest_git::Writer::find(&config, &dir.join("state")).unwrap()
}

#[cfg(unix)]
#[test]
fn an_agent_describes_what_would_be_committed() {
    let t = TestRepo::new();
    let agent = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(t.root.join(name), text).unwrap();
    write("a.txt", "one\n");
    write(".env", "TOKEN=secret\n");
    let repo = Repo::discover(&t.root).unwrap().unwrap();
    // Before the first commit, with nothing staged: everything.
    let text = repo.changes_to_describe(false, "").unwrap().unwrap();
    assert!(text.contains("added a.txt (+1 -0)"), "{text}");
    assert!(text.contains("\n+one\n") && text.contains("added .env"));
    assert!(!text.contains("secret") && !text.contains("# Recent commits"));
    t.git(&["add", "a.txt"]);
    t.git(&["commit", "-qm", "Start it"]);
    write("a.txt", "two\n");
    t.git(&["add", "a.txt"]);
    write("b.txt", "not staged\n");
    let text = repo
        .changes_to_describe(false, " for speed ")
        .unwrap()
        .unwrap();
    assert!(text.contains("# Recent commits\nStart it\n"), "{text}");
    assert!(text.contains("# What the author noted\nfor speed\n"));
    assert!(text.contains("\n-one\n+two\n") && !text.contains("b.txt"));
    // The last commit and what is staged, but not the rest.
    let text = repo.changes_to_describe(true, "").unwrap().unwrap();
    assert!(text.contains("added a.txt (+1 -0)\nchanged a.txt (+1 -1)\n"));
    assert!(!text.contains("b.txt"));

    let go = AtomicBool::new(false);
    let claude = writer(agent.path(), "printf '```\\nCount in twos\\n```\\n'");
    assert_eq!(claude.write(&text, &go).unwrap(), "Count in twos");
    let kept = |name: &str| std::fs::read_to_string(agent.path().join(name)).unwrap();
    assert_eq!(kept("input"), text);
    // Not in the repository, whose settings it would follow, and without tools.
    assert!(kept("pwd").trim_end().ends_with("state/commit-message"));
    assert!(kept("args").contains("--tools  --strict-mcp-config --safe-mode"));
    // An older version is asked without what it does not know.
    let old = "case \"$*\" in *--safe-mode*) echo \"error: unknown option '--safe-mode'\" >&2; exit 1;; esac; echo Old";
    assert_eq!(writer(agent.path(), old).write("x", &go).unwrap(), "Old");
    let args = kept("args");
    let last = args.lines().last().unwrap();
    assert!(last.contains("--tools  --strict-mcp-config"), "{last}");
    assert!(!last.contains("--safe-mode"));
    // But never with the tools of MCP servers.
    let older = "echo \"error: unknown option '--strict-mcp-config'\" >&2; exit 1";
    let e = writer(agent.path(), older).write("x", &go).unwrap_err();
    assert!(e.to_string().contains("too old"), "{e}");
    let out = writer(agent.path(), "echo 'Please run /login'; exit 1");
    let e = out.write("x", &go).unwrap_err().to_string();
    assert_eq!(e, "Claude Code: Please run /login");
    let slow = writer(agent.path(), "sleep 30");
    let e = slow.write("x", &AtomicBool::new(true)).unwrap_err();
    assert_eq!(e, hefest_git::GitError::Cancelled);
}

#[cfg(unix)]
#[test]
fn a_link_is_where_it_points_and_not_the_file_there() {
    use std::os::unix::fs::symlink;
    let t = TestRepo::new();
    let other = tempfile::tempdir().unwrap();
    let private = other.path().join("private");
    std::fs::write(&private, "hidden words\n").unwrap();
    std::fs::write(t.root.join("a.txt"), "one\n").unwrap();
    t.git(&["add", "a.txt"]);
    t.git(&["commit", "-qm", "init"]);
    symlink(&private, t.root.join("new")).unwrap();
    symlink("nowhere", t.root.join("broken")).unwrap();
    std::fs::remove_file(t.root.join("a.txt")).unwrap();
    symlink(&private, t.root.join("a.txt")).unwrap();
    let repo = Repo::discover(&t.root).unwrap().unwrap();
    let text = repo.changes_to_describe(false, "").unwrap().unwrap();
    assert!(!text.contains("hidden words"), "{text}");
    assert!(text.contains(&format!("+{}\n", private.display())));
    assert!(text.contains("+nowhere\n"), "{text}");
    let view = repo.diff_file("a.txt", Side::Unstaged, 3).unwrap();
    assert_eq!(view.text, private.display().to_string());
    // Lines of it cannot be staged into the file that was there.
    let e = repo.stage_lines("a.txt", &[]).unwrap_err();
    assert!(e.to_string().contains("symlink"), "{e}");
}

#[cfg(unix)]
#[test]
fn nothing_behind_a_linked_folder_is_read_or_written() {
    let t = TestRepo::new();
    std::fs::create_dir(t.root.join("d")).unwrap();
    std::fs::write(t.root.join("d/a.txt"), "one\ntwo\n").unwrap();
    t.git(&["add", "d/a.txt"]);
    t.git(&["commit", "-qm", "init"]);
    // The folder becomes a link to one outside, with a file of that name.
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().join("a.txt");
    std::fs::write(&outside, "hidden words\ntwo\nmore\n").unwrap();
    std::fs::remove_dir_all(t.root.join("d")).unwrap();
    std::os::unix::fs::symlink(other.path(), t.root.join("d")).unwrap();
    let repo = Repo::discover(&t.root).unwrap().unwrap();
    // Like for git, it is gone.
    let text = repo.changes_to_describe(false, "").unwrap().unwrap();
    assert!(text.contains("deleted d/a.txt (+0 -2)"), "{text}");
    assert!(!text.contains("hidden words"), "{text}");
    let line = PickedLine {
        added: true,
        line: 3,
        text: "more".into(),
    };
    assert!(repo.discard_lines("d/a.txt", &[line]).is_err());
    assert!(repo.write_file("d/a.txt", "x").is_err());
    assert!(repo.write_file("d", "x").is_err());
    assert!(repo.discard(&["d/other"]).is_err());
    let kept = std::fs::read_to_string(&outside).unwrap();
    assert_eq!(kept, "hidden words\ntwo\nmore\n");
    // Files that are really in it are.
    std::fs::write(t.root.join("b.txt"), "b\n").unwrap();
    repo.write_file("b.txt", "c\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(t.root.join("b.txt")).unwrap(),
        "c\n"
    );
}

#[test]
fn nothing_changed_is_nothing_to_describe() {
    let t = TestRepo::new();
    let repo = Repo::discover(&t.root).unwrap().unwrap();
    assert_eq!(repo.changes_to_describe(false, "").unwrap(), None);
}

/// After each change only that is looked at, and it says the same as looking at everything.
#[test]
fn a_few_files_are_looked_at_alone() {
    let t = TestRepo::new();
    let signs = "[x] and !.txt";
    for f in [
        "a.txt",
        "b.txt",
        "dir/c.txt",
        "dir/deep/d.txt",
        "directory.txt",
        signs,
    ] {
        t.write(f, "one\n");
    }
    t.commit_all("init");
    let r = t.repo();
    assert!(r.look(&Due::All).unwrap().entries.is_empty());
    let step = |what: &str, paths: &[&str], act: &dyn Fn()| {
        act();
        let mut due = Due::default();
        paths.iter().for_each(|p| due.add(p.to_string()));
        assert!(matches!(due, Due::These(_)), "{what}");
        let seen = r.look(&due).unwrap();
        assert_eq!(seen, r.status().unwrap(), "{what}");
        seen.entries.len()
    };
    let gone = |f: &str| std::fs::remove_file(t.root.join(f)).unwrap();
    assert_eq!(
        step("changed", &["a.txt"], &|| t.write("a.txt", "two\n")),
        1
    );
    assert_eq!(step("signs", &[signs], &|| t.write(signs, "two\n")), 2);
    step("new, and another", &["new.txt", "dir/c.txt"], &|| {
        t.write("new.txt", "n\n");
        t.write("dir/c.txt", "two\n");
    });
    step("a new folder", &["fresh"], &|| {
        t.write("fresh/x/y.txt", "y\n");
        t.write("fresh/z.txt", "z\n");
    });
    step("as it was", &["a.txt"], &|| t.write("a.txt", "one\n"));
    step("removed", &["b.txt", "new.txt"], &|| {
        gone("b.txt");
        gone("new.txt");
    });
    step("a folder removed", &["dir"], &|| {
        std::fs::remove_dir_all(t.root.join("dir")).unwrap();
    });
    step("a folder back", &["dir"], &|| {
        t.write("dir/c.txt", "one\n");
        t.write("dir/deep/d.txt", "one\n");
    });
    // What git did is noticed, whatever is due.
    step("staged", &["b.txt"], &|| {
        t.write("a.txt", "staged\n");
        t.git(&["add", "a.txt"]);
    });
    step("changed after that", &["a.txt"], &|| {
        t.write("a.txt", "more\n")
    });
    step("committed", &["b.txt"], &|| t.commit_all("second"));
    step("only git", &[Due::GIT], &|| _ = t.git(&["tag", "v1"]));
    step("another branch", &["b.txt"], &|| {
        _ = t.git(&["switch", "-qc", "other"])
    });

    // Only what is due is looked at: that is what makes it quick.
    t.write("a.txt", "unheard of\n");
    let mut due = Due::default();
    due.add("directory.txt".into());
    assert!(r.look(&due).unwrap().entries.is_empty());
    assert_eq!(r.look(&Due::All).unwrap().entries.len(), 1);
}

#[test]
fn a_repository_inside_stays_one_entry() {
    let t = TestRepo::new();
    t.write("a.txt", "a\n");
    t.commit_all("init");
    t.write("inner/x.txt", "x\n");
    git_in(&t.root.join("inner"), &["init", "-q"]);
    let r = t.repo();
    r.look(&Due::All).unwrap();
    t.write("inner/x.txt", "y\n");
    let mut due = Due::default();
    due.add("inner/x.txt".into());
    assert_eq!(r.look(&due).unwrap(), r.status().unwrap());
}

/// How long it takes in a large repository: `HEFEST_LARGE=folder cargo test … -- --ignored`.
#[test]
#[ignore = "needs a large repository"]
#[allow(clippy::print_stdout)] // It measures.
fn a_large_repository() {
    let root = PathBuf::from(std::env::var("HEFEST_LARGE").unwrap());
    let r = Repo::discover(&root).unwrap().unwrap();
    let time = |what: &str, due: &Due| {
        let start = std::time::Instant::now();
        let n = r.look(due).unwrap().entries.len();
        println!("{what}: {n} entries, {:?}", start.elapsed());
    };
    let (mut one, mut few) = (Due::default(), Due::default());
    one.add("kernel/fork.c".into());
    for p in ["kernel/fork.c", "mm/slab.h", "net/core/dev.c", "load/a.txt"] {
        few.add(p.into());
    }
    for _ in 0..3 {
        time("all", &Due::All);
        time("one", &one);
        time("few", &few);
    }
}
