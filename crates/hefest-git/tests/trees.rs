//! Worktrees next to each other, in real temporary repositories (requires `git` on PATH).
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use hefest_core::model::git::{RepoTrees, TreeState};
use hefest_diff::FileStatus;
use hefest_git::{Repo, Trees};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output();
    let out = out.unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {said}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// `app` in a folder of its own, with one commit.
fn app() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap().join("app");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("user.email", "t@example.com"),
        ("user.name", "Tester"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&root, &["config", k, v]);
    }
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(root.join("b.txt"), "b\n").unwrap();
    commit(&root, "Start");
    (dir, root)
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", message]);
}

fn open(root: &Path) -> Repo {
    Repo::discover(root).unwrap().unwrap()
}

fn look(root: &Path) -> RepoTrees {
    Trees::default().look(&open(root)).unwrap()
}

fn files(t: &TreeState) -> Vec<(&str, FileStatus, u32, u32, bool)> {
    let all = t.files.iter();
    all.map(|f| (f.path.as_str(), f.status, f.added, f.removed, f.uncommitted))
        .collect()
}

#[test]
fn every_worktree_says_what_it_changed() {
    let (_dir, root) = app();
    let repo = open(&root);
    let path = repo.add_tree("fix/login").unwrap();
    assert!(path.ends_with("app.worktrees/fix-login"), "{path:?}");
    // One commit there, one in main, and work that is in no commit.
    std::fs::write(path.join("a.txt"), "one\n2\n").unwrap();
    std::fs::write(path.join("c.txt"), "c\n").unwrap();
    commit(&path, "Fix the login");
    std::fs::write(root.join("b.txt"), "B\n").unwrap();
    commit(&root, "Go on");
    std::fs::write(path.join("a.txt"), "one\n2\n3\n").unwrap();
    std::fs::write(path.join("new.txt"), "new\n").unwrap();
    std::fs::remove_file(path.join("c.txt")).unwrap();
    std::fs::write(root.join("mine.txt"), "mine\n").unwrap();

    let all = look(&root);
    assert_eq!(
        (all.name.as_str(), all.base.as_deref()),
        ("app", Some("main"))
    );
    let [main, fix] = &all.trees[..] else {
        panic!("{all:?}");
    };
    assert!(main.main && !fix.main);
    assert_eq!(files(main), [("mine.txt", FileStatus::Added, 1, 0, true)]);
    assert_eq!((main.ahead, main.behind), (0, 0));
    assert_eq!((fix.ahead, fix.behind, fix.uncommitted), (1, 1, 3));
    assert_eq!(
        (fix.name().as_str(), fix.summary.as_str()),
        ("fix/login", "Fix the login")
    );
    // Main's change to b.txt is not this one's. What it added and took back is no change.
    assert_eq!(
        files(fix),
        [
            ("a.txt", FileStatus::Modified, 2, 1, true),
            ("new.txt", FileStatus::Added, 1, 0, true),
        ]
    );
    assert_eq!(fix.lines(), (3, 1));
    assert!(!fix.merged());
    // The same from inside a worktree, and as a diff.
    assert_eq!(look(&path), all);
    let diff = open(&path).tree_diff().unwrap();
    assert_eq!(diff.title, "fix/login, compared with main");
    let names: Vec<_> = diff.files.iter().map(|f| f.path()).collect();
    assert_eq!(names, ["a.txt", "new.txt"]);
    assert_eq!(diff.files[0].text.as_deref(), Some("one\n2\n3\n"));
}

#[test]
fn a_name_that_is_taken_gets_a_number() {
    let (_dir, root) = app();
    let repo = open(&root);
    assert_eq!(repo.free_branch("cart").unwrap(), "cart");
    // By a branch, and by a folder that is left of one.
    git(&root, &["branch", "cart"]);
    assert_eq!(repo.free_branch("cart").unwrap(), "cart-2");
    std::fs::create_dir_all(repo.new_tree_path("cart-2").unwrap()).unwrap();
    assert_eq!(repo.free_branch("cart").unwrap(), "cart-3");
    let made = repo.add_tree("cart-3").unwrap();
    assert!(made.join("a.txt").is_file());
}

#[test]
fn a_rename_stays_one_file() {
    let (_dir, root) = app();
    let path = open(&root).add_tree("move").unwrap();
    git(&path, &["mv", "a.txt", "moved.txt"]);
    let renamed = |status: &[TreeState]| {
        let f = &status[1].files[..];
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].from.as_deref(), Some("a.txt"));
        assert_eq!(
            (f[0].path.as_str(), f[0].status),
            ("moved.txt", FileStatus::Renamed)
        );
    };
    renamed(&look(&root).trees);
    commit(&path, "Move it");
    renamed(&look(&root).trees);
    std::fs::write(path.join("moved.txt"), "one\ntwo\nthree\n").unwrap();
    let all = look(&root);
    renamed(&all.trees);
    assert_eq!(all.trees[1].lines(), (1, 0));
}

#[test]
fn merging_and_removing_lose_nothing() {
    let (_dir, root) = app();
    let repo = open(&root);
    let path = repo.add_tree("fix").unwrap();
    std::fs::write(path.join("a.txt"), "one\nTWO\n").unwrap();
    let e = repo.merge_tree(&path).unwrap_err().to_string();
    assert!(e.contains("commit the changes"), "{e}");
    assert!(repo.remove_tree(&path, false).is_err());
    commit(&path, "Shout");
    let e = repo.remove_tree(&path, false).unwrap_err().to_string();
    assert!(e.contains("not merged"), "{e}");
    assert!(path.exists());
    // Conflicts are taken back.
    std::fs::write(root.join("a.txt"), "one\n2\n").unwrap();
    commit(&root, "Count");
    let e = repo.merge_tree(&path).unwrap_err().to_string();
    assert!(e.contains("conflicts with main"), "{e}");
    assert!(repo.status().unwrap().is_clean());
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\n2\n"
    );

    git(&path, &["reset", "-q", "--hard", "main"]);
    std::fs::write(path.join("a.txt"), "one\n2\n3\n").unwrap();
    commit(&path, "Count on");
    std::fs::write(root.join("b.txt"), "beside\n").unwrap();
    commit(&root, "Beside");
    assert_eq!(repo.merge_tree(&path).unwrap(), "Merged fix into main");
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\n2\n3\n"
    );
    let said = git(&root, &["log", "-1", "--format=%s"]);
    assert_eq!(said.trim(), "Merge branch 'fix'");
    assert!(look(&root).trees[1].merged());
    // It may be asked to remove the one it was found through.
    open(&path).remove_tree(&path, false).unwrap();
    assert!(!path.exists());
    assert_eq!(look(&root).trees.len(), 1);
    assert_eq!(git(&root, &["branch", "--list", "fix"]), "");
    assert!(repo.remove_tree(&root, true).is_err());
}

#[test]
fn unmerged_work_goes_only_when_forced() {
    let (_dir, root) = app();
    let repo = open(&root);
    let path = repo.add_tree("try").unwrap();
    std::fs::write(path.join("x.txt"), "x\n").unwrap();
    repo.remove_tree(&path, true).unwrap();
    assert!(!path.exists());
    // One whose folder was deleted by hand is said to be gone, and can be cleared away.
    let path = repo.add_tree("try").unwrap();
    std::fs::remove_dir_all(&path).unwrap();
    assert!(look(&root).trees[1].gone.is_some());
    repo.remove_tree(&path, false).unwrap();
    assert_eq!(look(&root).trees.len(), 1);
    for bad in ["", "..", "-", "a b"] {
        assert!(repo.add_tree(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn an_untrusted_repository_can_be_looked_at_only() {
    let (dir, root) = app();
    let path = open(&root).add_tree("fix").unwrap();
    std::fs::write(path.join("a.txt"), "changed\n").unwrap();
    let ran = dir.path().join("ran");
    let filter = format!("touch '{}'; cat", ran.display());
    git(&root, &["config", "filter.x.clean", &filter]);
    git(&root, &["config", "core.fsmonitor", &filter]);
    std::fs::write(path.join(".gitattributes"), "* filter=x\n").unwrap();
    let _ = std::fs::remove_file(&ran);
    let repo = Repo::discover_as(&root, false).unwrap().unwrap();
    let all = Trees::default().look(&repo).unwrap();
    assert_eq!(all.trees[1].files.len(), 2, "{all:?}");
    let own = Repo::discover_as(&path, false).unwrap().unwrap();
    assert_eq!(own.tree_diff().unwrap().files.len(), 2);
    assert!(!ran.exists());
    assert!(repo.add_tree("other").is_err());
    assert!(repo.merge_tree(&path).is_err());
    assert!(repo.remove_tree(&path, true).is_err());
    assert!(path.exists());
}

#[test]
fn a_worktree_of_another_repository_is_not_shown() {
    let (_dir, root) = app();
    let (_other, private) = app();
    std::fs::write(private.join("words.txt"), "hidden\n").unwrap();
    let path = open(&root).add_tree("fix").unwrap();
    // The repository says its worktree is that folder.
    let list = root.join(".git/worktrees/fix/gitdir");
    std::fs::write(list, private.join(".git").display().to_string()).unwrap();
    let all = look(&root);
    assert!(all.trees[1].gone.is_some(), "{all:?}");
    assert!(all.trees[1].files.is_empty());
    assert!(path.exists());
}

#[test]
fn work_that_cannot_be_compared_is_not_taken_for_merged() {
    let (_dir, root) = app();
    git(&root, &["branch", "-m", "main", "develop"]);
    let path = open(&root).add_tree("fix").unwrap();
    std::fs::write(path.join("c.txt"), "work\n").unwrap();
    commit(&path, "Work");
    // No usual name, no remote, and nothing checked out in the main one.
    git(&root, &["checkout", "-q", "--detach"]);
    let seen = look(&root);
    assert_eq!(seen.base, None);
    let fix = &seen.trees[1];
    assert!(!fix.merged());
    let (said, force) = fix.removing(None);
    assert!(force && said.contains("no main branch"), "{said}");
    let e = open(&root).remove_tree(&path, false).unwrap_err();
    assert!(e.to_string().contains("not merged"), "{e}");
    assert!(path.join("c.txt").exists());
    assert!(git(&root, &["branch"]).contains("fix"));
}

#[test]
fn a_worktree_that_cannot_be_read_is_left_alone() {
    let (_dir, root) = app();
    let path = open(&root).add_tree("fix").unwrap();
    std::fs::write(path.join("c.txt"), "work\n").unwrap();
    commit(&path, "Work");
    let index = git(&path, &["rev-parse", "--git-path", "index"]);
    std::fs::write(path.join(index.trim()), "garbage").unwrap();
    let fix = look(&root).trees.remove(1);
    assert!(fix.gone.is_some());
    assert!(!fix.removing(Some("main")).1);
    assert!(open(&root).remove_tree(&path, false).is_err());
    assert!(git(&root, &["branch"]).contains("fix"));
}

#[test]
fn forgetting_a_worktree_without_a_folder_keeps_its_branch_and_the_others() {
    let (_dir, root) = app();
    let repo = open(&root);
    let (one, two) = (repo.add_tree("one").unwrap(), repo.add_tree("two").unwrap());
    std::fs::remove_dir_all(&one).unwrap();
    // On a disk that is not connected now, say.
    std::fs::remove_dir_all(&two).unwrap();
    repo.remove_tree(&one, false).unwrap();
    let left = git(&root, &["worktree", "list"]);
    assert!(!left.contains("[one]") && left.contains("[two]"), "{left}");
    assert!(git(&root, &["branch"]).contains("one"));
}

#[test]
fn what_would_happen_to_a_worktree_is_known_before() {
    let (dir, root) = app();
    let there = dir.path().join("remote.git");
    git(
        &root,
        &["clone", "-q", "--bare", ".", there.to_str().unwrap()],
    );
    git(&root, &["remote", "add", "origin", there.to_str().unwrap()]);
    let repo = open(&root);
    let clash = repo.add_tree("clash").unwrap();
    std::fs::write(clash.join("a.txt"), "ONE\ntwo\n").unwrap();
    commit(&clash, "Shout");
    git(&clash, &["push", "-q", "-u", "origin", "clash"]);
    std::fs::write(clash.join("c.txt"), "c\n").unwrap();
    commit(&clash, "More");
    let well = repo.add_tree("well").unwrap();
    std::fs::write(well.join("c.txt"), "another c\n").unwrap();
    commit(&well, "Add c");
    std::fs::write(root.join("a.txt"), "1\ntwo\n").unwrap();
    commit(&root, "Count");
    std::fs::write(well.join("d.txt"), "d\n").unwrap();
    git(&root, &["worktree", "lock", well.to_str().unwrap()]);

    let all = look(&root);
    let of = |name: &str| all.trees.iter().find(|t| t.name() == name).unwrap();
    let (clash, well) = (of("clash"), of("well"));
    assert_eq!(clash.clashes, Some(vec!["a.txt".to_string()]));
    assert_eq!(well.clashes, Some(vec![]));
    assert_eq!(
        (clash.author.as_str(), &clash.earlier[..]),
        ("Tester", &["Shout".into()][..])
    );
    assert!(well.tree.locked && well.edited.is_some() && clash.edited.is_none());
    assert_eq!(all.published(clash).as_deref(), Some("1 to push"));
    assert_eq!(all.published(well).as_deref(), Some("Not published"));
    let both: Vec<String> = all.overlaps(well).iter().map(|o| o.says()).collect();
    assert_eq!(both, ["c.txt is also changed in clash"]);
    // Nothing was merged, and nobody who is not trusted is asked to.
    assert_eq!(git(&root, &["status", "--porcelain"]), "");
    let careful = Repo::discover_as(&root, false).unwrap().unwrap();
    let mut memory = Trees::default();
    let clashes = |all: RepoTrees| {
        all.trees
            .iter()
            .find(|t| t.name() == "clash")
            .unwrap()
            .clashes
            .clone()
    };
    assert_eq!(clashes(memory.look(&careful).unwrap()), None);
    assert!(
        clashes(memory.look(&repo).unwrap()).is_some(),
        "trusted since"
    );
}

#[test]
fn only_a_worktree_that_begins_at_the_base_is_the_repositorys_own_work() {
    let (_dir, root) = app();
    let repo = open(&root);
    let on = |b: &str| b.contains("shop-12");
    let new = repo.tree_for("shop-12-cart", on).unwrap();
    assert!(new.begun && new.path.ends_with("shop-12-cart"));
    // The next time it is found, whatever is in it by then.
    let again = repo.tree_for("shop-12-other", on).unwrap();
    assert_eq!((&again.path, again.begun), (&new.path, false));
    // Somebody else's branch, checked out for the first time.
    git(&root, &["branch", "shop-13-theirs"]);
    let theirs = repo.tree_for("shop-13-theirs", |b| b == "shop-13-theirs");
    assert!(!theirs.unwrap().begun);
    // Without trust one may be found, but not made.
    let strange = Repo::discover_as(&root, false).unwrap().unwrap();
    assert!(!strange.tree_for("x", on).unwrap().begun);
    assert!(strange.tree_for("shop-14", |b| b == "shop-14").is_err());
    // A list that names a folder of another repository is not believed.
    std::fs::remove_dir_all(&new.path).unwrap();
    std::fs::create_dir(&new.path).unwrap();
    git(&new.path, &["init", "-q"]);
    assert!(repo.tree_for("shop-12-cart", on).is_err());
}

#[test]
fn what_others_change_in_a_file_is_known() {
    let (_dir, root) = app();
    let repo = open(&root);
    let [ours, theirs, quiet] = ["ours", "theirs", "quiet"].map(|n| repo.add_tree(n).unwrap());
    let ask = |rel: &str| {
        let all = open(&ours).also_changed(rel).unwrap();
        let all = all.into_iter().map(|e| (e.name, e.uncommitted));
        all.collect::<Vec<_>>()
    };
    assert_eq!(ask("a.txt"), []);
    // Not committed, committed, and a file that is new there.
    std::fs::write(theirs.join("a.txt"), "ONE\ntwo\n").unwrap();
    std::fs::write(theirs.join("new.txt"), "x\n").unwrap();
    assert_eq!(ask("a.txt"), [("theirs".to_string(), true)]);
    assert_eq!(ask("new.txt"), [("theirs".to_string(), true)]);
    commit(&theirs, "Shout");
    assert_eq!(ask("a.txt"), [("theirs".to_string(), false)]);
    assert_eq!(ask("b.txt"), []);
    // What the main branch got is not somebody's work in progress; what lies there is.
    std::fs::write(root.join("b.txt"), "B\n").unwrap();
    assert_eq!(ask("b.txt"), [("main".to_string(), true)]);
    commit(&root, "Go on");
    assert_eq!(ask("b.txt"), []);
    // One that only stayed behind changed nothing.
    commit_file(&ours, "a.txt", "1\n");
    let from_quiet = open(&quiet).also_changed("b.txt").unwrap();
    assert!(from_quiet.is_empty());
    // The same change is no news.
    std::fs::write(ours.join("a.txt"), "ONE\ntwo\n").unwrap();
    assert_eq!(ask("a.txt"), []);
    // It can be asked about a repository that is not trusted.
    let careful = Repo::discover_as(&quiet, false).unwrap().unwrap();
    assert_eq!(careful.also_changed("a.txt").unwrap().len(), 2);
}

fn commit_file(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
    commit(dir, "Change it");
}

#[test]
fn looking_leaves_the_folder_as_it_is() {
    let (_dir, root) = app();
    // Else the folder is seen to change with every look, and is looked at again without end.
    let filled = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let folder = std::fs::File::open(&root);
    if folder.and_then(|f| f.set_modified(filled)).is_err() {
        return; // Windows opens no folder as a file.
    }
    for trusted in [true, false] {
        let repo = Repo::discover_as(&root, trusted).unwrap().unwrap();
        repo.status().unwrap();
        repo.tree_diff().unwrap();
        let now = std::fs::metadata(&root).unwrap().modified().unwrap();
        assert_eq!(now, filled, "trusted: {trusted}");
    }
}
