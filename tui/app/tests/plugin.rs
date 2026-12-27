//! `hefest plugin`, from a repository that stands in for one on GitHub.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

/// What it printed, and whether it went well.
fn hefest(home: &Path, repo: &Path, args: &[&str], answer: &str) -> (String, bool) {
    let mut run = Command::new(env!("CARGO_BIN_EXE_hefest"));
    for (name, dir) in [("CONFIG", "config"), ("DATA", "data"), ("STATE", "state")] {
        run.env(format!("HEFEST_{name}_DIR"), home.join(dir));
    }
    // Git takes the folder when asked for the address.
    let folder = repo.to_string_lossy().replace('\\', "/");
    run.env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", format!("url.{folder}.insteadOf"))
        .env("GIT_CONFIG_VALUE_0", "https://github.com/me/tool")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = run.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(answer.as_bytes());
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let mut text = String::from_utf8(out.stdout).unwrap();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (text, out.status.success())
}

#[test]
fn a_plugin_is_shown_before_it_is_installed() {
    let dir = tempfile::tempdir().unwrap();
    let (home, repo) = (dir.path().join("home"), dir.path().join("repo"));
    std::fs::create_dir_all(&repo).unwrap();
    let write = |command: &str| {
        let text = format!(
            "name: pods\ndescription: Pods\ncommands:\n  - {{title: Pods, run: {command}}}\n"
        );
        std::fs::write(repo.join("plugin.yaml"), text).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "it"]);
    };
    git(&repo, &["init", "-q"]);
    write("k9s");
    let kept = home.join("data/plugins/pods/plugin.yaml");
    let run = |args: &[&str], answer: &str| hefest(&home, &repo, args, answer);

    // Without a yes nothing happens, also when nobody is there to say it.
    for answer in ["n\n", "\n", ""] {
        let (text, ok) = run(&["plugin", "add", "me/tool"], answer);
        assert!(ok && text.contains("  k9s\n"), "{text}");
        assert!(text.contains("Nothing was installed") && !kept.exists());
    }
    let (text, _) = run(&["plugin", "add", "me/tool"], "y\n");
    assert!(text.contains("Installed pods") && kept.is_file(), "{text}");
    let (text, _) = run(&["plugin"], "");
    assert!(
        text.contains("from me/tool") && text.contains("typescript"),
        "{text}"
    );

    let (text, _) = run(&["plugin", "update"], "");
    assert!(text.contains("pods is up to date"), "{text}");
    write("k9s --readonly");
    let (text, _) = run(&["plugin", "update"], "n\n");
    assert!(text.contains("(new) k9s --readonly") && text.contains("stays as it was"));
    let (text, _) = run(&["plugin", "update", "pods", "--yes"], "");
    assert!(text.contains("Updated pods"), "{text}");
    assert!(
        std::fs::read_to_string(&kept)
            .unwrap()
            .contains("--readonly")
    );

    let (_, ok) = run(&["plugin", "remove", "pods"], "");
    assert!(ok && !kept.exists());
    let (text, ok) = run(&["plugin", "add", "ext::sh"], "y\n");
    assert!(!ok && text.contains("https://"), "{text}");
    assert!(!run(&["plugin", "nonsense"], "").1);
}
