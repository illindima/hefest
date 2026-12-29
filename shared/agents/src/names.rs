//! What to call an agent: after the branch of its worktree, or after what it was first asked.

use std::path::Path;

use hefest_core::model::agent::AgentInfo;

/// The longest name taken from a request or a branch.
const LONGEST: usize = 44;

/// `claude 1`: a name that only stands in for a better one.
pub fn stand_in(program: &str, name: &str) -> bool {
    let number = name.strip_prefix(program);
    number.is_some_and(|n| n.trim().parse::<u32>().is_ok())
}

/// The name of a new agent in `folder`. The branch of a worktree says what it is for; without
/// one, its first request will.
pub fn first<'a>(
    program: &str,
    folder: &Path,
    others: impl Iterator<Item = &'a AgentInfo>,
) -> String {
    let taken: Vec<&str> = others.map(|a| a.name.as_str()).collect();
    let free = |name: &String| !taken.contains(&name.as_str());
    let tree = || folder.join(".git").is_file().then(|| branch(folder))?;
    let numbered = || (1..).map(|n| format!("{program} {n}")).find(free);
    tree()
        .filter(free)
        .or_else(numbered)
        .unwrap_or_else(|| program.to_string())
}

/// A conversation's name from its first request. Commands like `/model` say nothing about it.
pub fn from_request(request: &str) -> Option<String> {
    let line = request.lines().find(|l| !l.trim().is_empty())?.trim();
    if line.starts_with('/') {
        return None;
    }
    // Files mentioned in front of the request.
    let said: Vec<&str> = line
        .split_whitespace()
        .skip_while(|w| w.starts_with('@'))
        .collect();
    let name = hefest_brain::one_line(&said.join(" "), LONGEST);
    let mut letters = name.chars().filter(|c| !c.is_control());
    let first = letters.next()?;
    Some(first.to_uppercase().chain(letters).collect())
}

/// The branch checked out in `folder` or a folder above it. Only reads files: git, which a
/// repository can make run programs, is not asked.
pub fn branch(folder: &Path) -> Option<String> {
    let read = |path: &Path| hefest_sys::files::read_text(path, 4096).ok();
    let place = folder.ancestors().map(|a| a.join(".git"));
    let git = place.into_iter().find(|g| g.exists())?;
    let dir = match read(&git) {
        // A worktree has a file there that says where its folder is.
        Some(text) => git.parent()?.join(
            text.strip_prefix("gitdir:")?
                .trim_end_matches(['\n', '\r'])
                .trim(),
        ),
        None => git,
    };
    let head = read(&dir.join("HEAD"))?;
    let name = head.trim().strip_prefix("ref: refs/heads/")?;
    let clean: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
    (!clean.is_empty()).then_some(clean)
}

/// How long the name of a branch gets that is made from what somebody wrote.
const BRANCH: usize = 40;

/// A branch for what somebody wrote: the name of one as it is, else its first words.
pub fn branch_of(text: &str) -> String {
    let text = text.trim();
    let plain = |c: char| c.is_alphanumeric() || "-_/.".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_string();
    }
    let words = text.split(|c: char| !c.is_alphanumeric());
    let mut out = String::new();
    for word in words.filter(|w| !w.is_empty()) {
        if !out.is_empty() && out.chars().count() + 1 + word.chars().count() > BRANCH {
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.extend(word.chars().take(BRANCH).flat_map(char::to_lowercase));
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_branch_is_named_by_what_it_is_for() {
        assert_eq!(branch_of("Discounts in the cart"), "discounts-in-the-cart");
        assert_eq!(branch_of(" fix/login-2 "), "fix/login-2");
        assert_eq!(branch_of("Знижки в кошику!"), "знижки-в-кошику");
        assert_eq!(branch_of("a: b; rm -rf ~"), "a-b-rm-rf");
        assert_eq!(branch_of("?!"), "");
        let long = branch_of(&"many words ".repeat(20));
        assert!(
            long.chars().count() <= BRANCH && long.ends_with("-many"),
            "{long}"
        );
        assert_eq!(branch_of(&format!("{} x", "y".repeat(90))).len(), BRANCH);
    }

    #[test]
    fn the_first_request_names_the_conversation() {
        let name = |p: &str| from_request(p);
        assert_eq!(
            name("fix the heat loss\nplease").as_deref(),
            Some("Fix the heat loss")
        );
        assert_eq!(
            name("@src/a.rs#L3 why is this here").as_deref(),
            Some("Why is this here")
        );
        assert_eq!(name("/model opus"), None);
        assert_eq!(name("  \n "), None);
        assert_eq!(name("@a.rs"), None);
        assert!(name(&"long ".repeat(40)).unwrap().chars().count() <= 45);
        assert!(stand_in("claude", "claude 12") && !stand_in("claude", "claude says"));
    }

    #[test]
    fn a_worktree_is_named_after_its_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (main, tree) = (dir.path().join("main"), dir.path().join("tree"));
        let own = main.join(".git/worktrees/tree");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(tree.join("src")).unwrap();
        std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(own.join("HEAD"), "ref: refs/heads/fix/heat\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
        assert_eq!(branch(&main).as_deref(), Some("main"));
        assert_eq!(branch(&tree.join("src")).as_deref(), Some("fix/heat"));
        assert_eq!(branch(dir.path()), None);

        let mut agents = vec![AgentInfo::new("claude", "claude 1".into())];
        assert_eq!(first("claude", &main, agents.iter()), "claude 2");
        assert_eq!(first("claude", &tree, agents.iter()), "fix/heat");
        agents.push(AgentInfo::new("claude", "fix/heat".into()));
        assert_eq!(first("claude", &tree, agents.iter()), "claude 2");
        // Between commits there is no branch.
        std::fs::write(main.join(".git/HEAD"), "0123456789\n").unwrap();
        assert_eq!(branch(&main), None);
    }
}
