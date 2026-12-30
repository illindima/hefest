//! Conflicts of every kind, in real repositories: taking a side, bringing them back, going on
//! and stopping.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use hefest_core::model::git::{Clash, Operation, Status, Taken};
use hefest_git::{Counts, Repo, Went};

struct Demo {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Demo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let d = Self { _dir: dir, root };
        d.git(&["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.email", "t@example.com"),
            ("user.name", "Tester"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            d.git(&["config", k, v]);
        }
        d
    }

    fn try_git(&self, args: &[&str]) -> bool {
        let mut git = Command::new("git");
        git.env("GIT_EDITOR", "true");
        let out = git.arg("-C").arg(&self.root).args(args).output().unwrap();
        out.status.success()
    }

    fn git(&self, args: &[&str]) {
        assert!(self.try_git(args), "git {args:?}");
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.root.join(rel), text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    fn repo(&self) -> Repo {
        Repo::discover(&self.root).unwrap().unwrap()
    }

    /// `guests` and `main` both changed `cart`, `main` deleted `old` which `guests` changed,
    /// the other way round for `gone`, and both added `new`.
    fn merging() -> Self {
        let d = Self::new();
        for f in ["cart", "old", "gone"] {
            d.write(f, "one\ntwo\nthree\n");
        }
        d.write("logo", "a\0b");
        d.commit("base");
        d.git(&["switch", "-q", "-c", "guests"]);
        d.write("cart", "one\nTWO of guests\nthree\n");
        d.write("old", "still used\n");
        std::fs::remove_file(d.root.join("gone")).unwrap();
        d.write("new", "guests\n");
        d.write("logo", "a\0guests");
        d.commit("guests");
        d.git(&["switch", "-q", "main"]);
        d.write("cart", "one\nTWO of main\nthree\n");
        std::fs::remove_file(d.root.join("old")).unwrap();
        d.write("gone", "still here\n");
        d.write("new", "main\n");
        d.write("logo", "a\0main");
        d.commit("main");
        assert!(!d.try_git(&["merge", "guests"]));
        d
    }
}

fn clashes(s: &Status) -> Vec<(&str, Clash)> {
    let all = s.conflicts();
    all.map(|e| (e.path.as_str(), e.conflict.unwrap()))
        .collect()
}

#[test]
fn a_merge_knows_its_sides_and_every_kind_of_conflict() {
    let d = Demo::merging();
    let r = d.repo();
    let s = r.status().unwrap();
    let m = s.merging.clone().unwrap();
    assert_eq!((m.ours.as_str(), m.theirs.as_str()), ("main", "guests"));
    assert_eq!(
        clashes(&s),
        [
            ("cart", Clash::BothChanged),
            ("gone", Clash::TheirsDeleted),
            ("logo", Clash::BothChanged),
            ("new", Clash::BothAdded),
            ("old", Clash::OursDeleted),
        ]
    );
    assert_eq!(s, r.status_cli().unwrap());
    assert_eq!(s.resolved(), (0, 5));
    assert_eq!(s.clash("old").unwrap().says(&m), "deleted in main");

    let cart = r.in_conflict("cart").unwrap().unwrap();
    assert_eq!(cart.base.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!(cart.ours.as_deref(), Some("one\nTWO of main\nthree\n"));
    assert_eq!(cart.theirs.as_deref(), Some("one\nTWO of guests\nthree\n"));
    assert!(cart.text.unwrap().contains("<<<<<<<") && !cart.binary);
    let old = r.in_conflict("old").unwrap().unwrap();
    assert_eq!(
        (old.ours, old.theirs.as_deref()),
        (None, Some("still used\n"))
    );
    assert!(r.in_conflict("logo").unwrap().unwrap().binary);
    assert!(r.in_conflict("nothing").unwrap().is_none());
    assert!(r.take("nothing", Taken::Ours).is_err());
}

#[test]
fn a_side_is_taken_and_conflicts_come_back() {
    let d = Demo::merging();
    let r = d.repo();
    r.take("cart", Taken::Theirs).unwrap();
    assert_eq!(d.read("cart"), "one\nTWO of guests\nthree\n");
    r.take("logo", Taken::Ours).unwrap();
    assert_eq!(d.read("logo"), "a\0main");
    // It stays deleted, or as it was edited meanwhile.
    r.take("old", Taken::Ours).unwrap();
    assert!(!d.root.join("old").exists());
    d.write("gone", "edited\n");
    r.take("gone", Taken::Ours).unwrap();
    assert_eq!(d.read("gone"), "edited\n");
    let s = r.status().unwrap();
    assert_eq!((clashes(&s).len(), s.resolved()), (1, (4, 5)));

    for f in ["cart", "old", "gone"] {
        r.unresolve(f).unwrap();
    }
    let s = r.status().unwrap();
    assert_eq!((clashes(&s).len(), s.resolved()), (4, (1, 5)));
    assert!(d.read("cart").contains("<<<<<<<"));
    assert_eq!(d.read("old"), "still used\n");

    r.give_up(Operation::Merge).unwrap();
    let s = r.status().unwrap();
    assert!(s.is_clean() && s.operation.is_none() && s.merging.is_none());
    assert_eq!(d.read("cart"), "one\nTWO of main\nthree\n");
}

#[test]
fn staging_everything_leaves_conflicts_alone() {
    let d = Demo::merging();
    let r = d.repo();
    d.write("more", "x\n");
    r.stage_all().unwrap();
    let s = r.status().unwrap();
    assert_eq!(clashes(&s).len(), 5);
    assert!(s.staged().any(|e| e.path == "more"));
    // Nor does taking everything out of the commit lose them.
    r.unstage_all().unwrap();
    let s = r.status().unwrap();
    assert_eq!(
        (clashes(&s).len(), s.operation),
        (5, Some(Operation::Merge))
    );
    assert!(s.staged().next().is_none());
}

#[test]
fn a_merge_is_finished_with_its_message() {
    let d = Demo::merging();
    let r = d.repo();
    assert!(r.go_on(Operation::Merge).is_err());
    for f in ["cart", "logo", "new", "old", "gone"] {
        r.take(f, Taken::Ours).unwrap();
    }
    assert_eq!(
        r.prepared_message().as_deref(),
        Some("Merge branch 'guests'")
    );
    assert_eq!(r.go_on(Operation::Merge).unwrap(), Went::Done);
    let s = r.status().unwrap();
    assert!(s.is_clean() && s.operation.is_none());
    assert_eq!(r.head_message().unwrap().unwrap(), "Merge branch 'guests'");
}

#[test]
fn a_rebase_goes_on_from_commit_to_commit() {
    let d = Demo::new();
    d.write("a", "base\n");
    d.commit("base");
    d.git(&["switch", "-q", "-c", "work"]);
    for text in ["first\n", "second\n", "third\n"] {
        d.write("a", text);
        d.commit(text.trim());
    }
    d.git(&["switch", "-q", "main"]);
    d.write("a", "main\n");
    d.commit("on main");
    d.git(&["switch", "-q", "work"]);
    assert!(!d.try_git(&["rebase", "main"]));
    let r = d.repo();
    let m = r.status().unwrap().merging.unwrap();
    // Ours is what it is put on.
    assert_eq!((m.ours.as_str(), m.theirs.as_str()), ("main", "work"));
    assert_eq!(m.step, Some((1, 3)));
    d.write("a", "both\n");
    r.mark_resolved(&["a"]).unwrap();
    assert_eq!(r.go_on(Operation::Rebase).unwrap(), Went::On);
    assert_eq!(r.status().unwrap().merging.unwrap().step, Some((2, 3)));
    assert_eq!(r.leave_out(Operation::Rebase).unwrap(), Went::On);
    r.take("a", Taken::Theirs).unwrap();
    assert_eq!(r.go_on(Operation::Rebase).unwrap(), Went::Done);
    let s = r.status().unwrap();
    assert!(s.operation.is_none() && s.is_clean());
    assert_eq!(d.read("a"), "third\n");
}

#[test]
fn picked_commits_and_stashes_have_names_too() {
    let d = Demo::new();
    d.write("a", "base\n");
    d.commit("base");
    d.git(&["switch", "-q", "-c", "work"]);
    d.write("a", "work\n");
    d.commit("Retry payments");
    d.git(&["switch", "-q", "main"]);
    d.write("a", "main\n");
    d.commit("on main");
    assert!(!d.try_git(&["cherry-pick", "work"]));
    let r = d.repo();
    let m = r.status().unwrap().merging.unwrap();
    assert!(m.theirs.ends_with(" Retry payments"), "{}", m.theirs);
    r.give_up(Operation::CherryPick).unwrap();
    d.write("a", "put away\n");
    d.git(&["stash", "-q"]);
    d.write("a", "other\n");
    d.commit("other");
    assert!(!d.try_git(&["stash", "pop"]));
    let s = r.status().unwrap();
    assert_eq!(
        (s.operation, s.merging.unwrap().theirs.as_str()),
        (None, "the stash")
    );
    r.take("a", Taken::Theirs).unwrap();
    assert_eq!(d.read("a"), "put away\n");
}

#[test]
fn lines_are_counted_on_both_sides() {
    let d = Demo::new();
    d.write("a", "1\n2\n3\n");
    d.write("logo", "a\0b");
    d.commit("base");
    d.write("a", "1\ntwo\n3\n");
    d.git(&["add", "a"]);
    d.write("a", "1\ntwo\n3\n4\n5\n");
    d.write("new", "x\ny\n");
    d.write("logo", "a\0c");
    let r = d.repo();
    let counts = Counts::default().follow(&r, &r.status().unwrap());
    assert_eq!(counts.of("a", true), Some((1, 1)));
    assert_eq!(counts.of("a", false), Some((2, 0)));
    assert_eq!(counts.of("new", false), Some((2, 0)));
    assert_eq!(counts.of("logo", false), None);
    d.write("new", "x\ny\nand z\n");
    let counts = counts.follow(&r, &r.status().unwrap());
    assert_eq!(counts.of("new", false), Some((3, 0)));
}

/// What is staged may be large where the file itself is small, or gone.
#[test]
fn large_versions_are_not_counted() {
    let d = Demo::new();
    let large = "a line\n".repeat(200_000);
    d.write("was", &large);
    d.write("is", "one\n");
    d.commit("base");
    d.write("was", "one\n");
    d.write("is", &large);
    d.git(&["add", "-A"]);
    d.write("is", "one\n");
    d.write("small", "one\n");
    let r = d.repo();
    let counts = Counts::default().follow(&r, &r.status().unwrap());
    assert_eq!(counts.of("was", true), None);
    assert_eq!(counts.of("is", true), None);
    assert_eq!(counts.of("is", false), None);
    assert_eq!(counts.of("small", false), Some((1, 0)));
}

/// A repository from someone else: git's message there may be a link to a file of the user's.
#[cfg(unix)]
#[test]
fn a_message_that_is_a_link_is_not_read() {
    let d = Demo::merging();
    let r = d.repo();
    assert!(r.prepared_message().is_some());
    let other = tempfile::tempdir().unwrap();
    let secret = other.path().join("key");
    std::fs::write(&secret, "secret\n").unwrap();
    let message = r.git_dir().join("MERGE_MSG");
    std::fs::remove_file(&message).unwrap();
    std::os::unix::fs::symlink(&secret, &message).unwrap();
    assert_eq!(r.prepared_message(), None);
    let status = r.status().unwrap();
    assert!(!status.merging.unwrap().theirs.contains("secret"));
}
