//! Several folders, each a repository, open together.

use hefest_core::DiffTarget;
use hefest_core::model::find::SearchQuery;
use hefest_tui_view::GitRequest;

use super::*;

/// `web` with a changed file, and `api` with two.
struct Two {
    _dir: tempfile::TempDir,
    web: PathBuf,
    api: PathBuf,
    data: PathBuf,
}

fn two() -> Two {
    let dir = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(dir.path()).unwrap();
    let make = |name: &str| {
        let root = base.join(name);
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", name]);
        for (k, v) in [
            ("user.name", "T"),
            ("user.email", "t@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&root, &["config", k, v]);
        }
        std::fs::write(root.join("a.txt"), format!("needle of {name}\n")).unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", &format!("first of {name}")]);
        root
    };
    let (web, api) = (make("web"), make("api"));
    std::fs::write(web.join("a.txt"), "needle of web, changed\n").unwrap();
    std::fs::write(api.join("a.txt"), "needle of api, changed\n").unwrap();
    std::fs::write(api.join("new.txt"), "new\n").unwrap();
    let data = base.join("data");
    std::fs::create_dir(&data).unwrap();
    Two {
        _dir: dir,
        web,
        api,
        data,
    }
}

fn open(two: &Two) -> App {
    let mut a = app(&two.web);
    a.set_workplaces_file(hefest_sys::workplaces::file(&two.data));
    a.open_workspace(two.web.clone());
    a
}

fn shown(a: &App) -> Option<(String, usize)> {
    let g = a.state.git.as_ref()?;
    Some((g.branch.clone(), g.changes))
}

fn is(a: &App, branch: &str, changes: usize) -> bool {
    shown(a) == Some((branch.into(), changes))
}

async fn both(a: &mut App) {
    pump(a, "both repositories", |a| {
        a.git_info().is_some_and(|i| {
            let tabs: Vec<_> = i
                .repos
                .iter()
                .map(|r| (r.name.as_str(), r.changes))
                .collect();
            tabs == [("web", 1), ("api", 2)]
        }) && a.index.files().len() == 3
    })
    .await;
}

fn open_file(a: &mut App, path: PathBuf) {
    a.dispatch(Action::OpenFile { path, line: None });
}

#[tokio::test]
async fn search_and_git_work_across_the_folders() {
    let two = two();
    let mut a = open(&two);
    pump(&mut a, "web", |a| is(a, "web", 1) && a.indexed).await;
    assert_eq!(a.index.files(), ["a.txt"]);
    a.dispatch(Action::AddFolder(two.api.clone()));
    both(&mut a).await;
    assert_eq!(a.index.files(), ["api/a.txt", "api/new.txt", "web/a.txt"]);
    assert!(is(&a, "web: web", 1), "{:?}", shown(&a));

    // One search finds what is in both.
    a.dispatch(Action::OpenSearch);
    let pane = a.state.focused();
    a.start_search(
        pane,
        SearchQuery {
            pattern: "needle".into(),
            ..SearchQuery::default()
        },
    );
    pump(&mut a, "hits", |a| !a.searches.contains_key(&pane)).await;
    let text = screen(&mut a);
    assert!(
        text.contains("web/a.txt") && text.contains("api/a.txt"),
        "{text}"
    );

    // The repository follows the file in front.
    open_file(&mut a, two.api.join("a.txt"));
    pump(&mut a, "api", |a| is(a, "api: api", 2)).await;
    open_file(&mut a, two.web.join("a.txt"));
    pump(&mut a, "web", |a| is(a, "web: web", 1)).await;

    // What is staged and committed goes to the one that is shown, and to no other.
    type_keys(&mut a, "ctrl+g ] a");
    pump(&mut a, "staged in api", |a| {
        is(a, "api: api", 2) && git_status(a).is_some_and(|s| s.staged().count() == 2)
    })
    .await;
    type_keys(&mut a, "c");
    for c in "Only api".chars() {
        a.on_input(InputEvent::Key(hefest_core::Key::char(c)));
    }
    type_keys(&mut a, "ctrl+s");
    pump(&mut a, "committed", |a| is(a, "api: api", 0)).await;
    assert_eq!(
        git(&two.api, &["log", "--format=%s"]),
        "Only api\nfirst of api\n"
    );
    assert_eq!(git(&two.web, &["log", "--format=%s"]), "first of web\n");
    assert_eq!(git(&two.web, &["diff", "--cached", "--name-only"]), "");
}

#[tokio::test]
async fn a_diff_and_blame_stay_with_their_repository() {
    let two = two();
    let mut a = open(&two);
    a.dispatch(Action::AddFolder(two.api.clone()));
    both(&mut a).await;
    // Both have an a.txt that is changed.
    a.dispatch(Action::OpenDiff(DiffTarget::File {
        path: "a.txt".into(),
        staged: false,
    }));
    let diff = a.state.focused();
    pump(&mut a, "diff", |a| {
        a.panes.get(diff).is_some_and(|p| p.title() == "Diff a.txt")
    })
    .await;
    let api = a.repo_id(&two.api);
    a.git_request(diff, GitRequest::ShowRepo(api));
    assert!(is(&a, "api: api", 2));
    // The pane still shows the one of web: what is staged there is staged in web.
    a.state.tab_mut().focused = diff;
    type_keys(&mut a, "s");
    pump(&mut a, "staged", |_| {
        git(&two.web, &["diff", "--cached", "--name-only"]) == "a.txt\n"
    })
    .await;
    assert_eq!(git(&two.api, &["diff", "--cached", "--name-only"]), "");

    // Who wrote a line is asked where the file is, whatever is shown.
    let web = a.repo_id(&two.web);
    open_file(&mut a, two.api.join("a.txt"));
    pump(&mut a, "open", |a| {
        editor_text(a).is_some_and(|t| t.contains("api"))
    })
    .await;
    a.git_request(diff, GitRequest::ShowRepo(web));
    a.dispatch(Action::Git(hefest_tui_state::GitCommand::Blame));
    let file = two.api.join("a.txt");
    pump(&mut a, "blamed", |a| {
        a.git.iter().any(|(id, g)| id == api && g.blamed(&file))
    })
    .await;
}

#[tokio::test]
async fn folders_stay_together_and_can_be_taken_out() {
    let two = two();
    let mut a = open(&two);
    a.dispatch(Action::AddFolder(two.api.clone()));
    both(&mut a).await;
    // Neither twice, nor one inside or around another.
    std::fs::create_dir(two.api.join("src")).unwrap();
    for path in [&two.api, &two.api.join("src"), &two.data.join("..")] {
        a.dispatch(Action::AddFolder(path.clone()));
        assert_eq!(a.index.places().title(), "web + api");
    }

    let mut again = open(&two);
    both(&mut again).await;
    open_file(&mut again, two.api.join("a.txt"));
    pump(&mut again, "open", |a| editor_text(a).is_some()).await;
    type_keys(&mut again, "x");
    again.dispatch(Action::RemoveFolder(None));
    type_keys(&mut again, "enter");
    let said = again.state.status.as_ref().unwrap().text.clone();
    assert!(
        said.contains("unsaved") || again.index.places().many(),
        "{said}"
    );
    type_keys(&mut again, "ctrl+z");
    again.dispatch(Action::RemoveFolder(Some(two.api.clone())));
    pump(&mut again, "alone", |a| is(a, "web", 1) && a.indexed).await;
    assert_eq!(again.index.files(), ["a.txt"]);
    assert!(two.api.join("a.txt").is_file());
    let mut third = open(&two);
    pump(&mut third, "alone", |a| is(a, "web", 1) && a.indexed).await;
    assert!(!third.index.places().many());
}

#[tokio::test]
async fn each_folder_is_trusted_by_itself_and_has_its_own_servers() {
    let two = two();
    for root in [&two.web, &two.api] {
        std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
    }
    let answers = hefest_sys::trust::file(&two.data);
    hefest_sys::trust::keep(&answers, &two.web, true).unwrap();
    let mut a = app(&two.web);
    let roots = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (fake, seen) = (
        hefest_lsp::fake::Server::start(|_, _| Vec::new()),
        roots.clone(),
    );
    a.lsp = lsp::Lsp::with_connect(Box::new(move |_, root, on_event| {
        seen.lock().unwrap().push(root.to_path_buf());
        Ok(fake.connect(root, on_event))
    }));
    a.set_trust_file(answers.clone());
    a.open_workspace(two.web.clone());
    let started = |root: &PathBuf| roots.lock().unwrap().contains(root);
    open_file(&mut a, two.web.join("main.rs"));
    pump(&mut a, "web's server", |_| started(&two.web)).await;

    a.dispatch(Action::AddFolder(two.api.clone()));
    let text = screen(&mut a);
    assert!(text.contains("trust the authors of api"), "{text}");
    type_keys(&mut a, "enter"); // Not trusted.
    open_file(&mut a, two.api.join("main.rs"));
    pump(&mut a, "open", |a| {
        a.docs.get(&two.api.join("main.rs")).is_some()
    })
    .await;
    a.sync_lsp();
    assert!(!started(&two.api) && a.trusts.yes(&two.web));
    assert_eq!(hefest_sys::trust::answer(&answers, &two.api), Some(false));
    // Asked again, it is about the folder of the file in front.
    a.dispatch(Action::AskTrust);
    type_keys(&mut a, "down enter");
    pump(&mut a, "api's server", |_| started(&two.api)).await;
    assert_eq!(hefest_sys::trust::answer(&answers, &two.api), Some(true));
}

#[tokio::test]
async fn files_go_from_one_folder_to_the_other() {
    let two = two();
    let mut a = open(&two);
    a.dispatch(Action::AddFolder(two.api.clone()));
    both(&mut a).await;
    let from = "api/new.txt".to_string();
    a.file_op(PromptKind::MovePath { from }, "web/".into());
    pump(&mut a, "moved", |a| {
        a.index.contains("web/new.txt") && !a.index.contains("api/new.txt")
    })
    .await;
    assert!(two.web.join("new.txt").is_file());
    let whole = PromptKind::DeletePath { rel: "api".into() };
    a.file_op(whole, "yes".into());
    pump(&mut a, "refused", |a| {
        let said = a.state.status.as_ref();
        said.is_some_and(|s| s.text.contains("whole folder"))
    })
    .await;
    assert!(two.api.join("a.txt").is_file());
}
