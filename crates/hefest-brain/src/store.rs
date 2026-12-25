//! Notes on disk: where each scope lives, loading, saving, moving and capturing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::clock::today;
use crate::note::{Kind, Note, Scope, slug};
use crate::secrets;
use hefest_sys::files;

/// The folders of each scope, for one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    /// `<workspace>/.hefest/brain` (none: no project open). The project has a brain only
    /// once this folder exists ([`create_project_brain`]).
    pub repo: Option<PathBuf>,
    /// The same in the other folders that are open with it: their notes are read too.
    pub more: Vec<PathBuf>,
    /// The global brain, `~/.hefest/brain` by default.
    pub global: PathBuf,
    /// `<global>/inbox/<project>`: proposals from earlier versions, still listed.
    pub inbox: PathBuf,
}

impl Dirs {
    /// `global`: the global brain folder (`~/.hefest/brain`).
    pub fn new(workspace: Option<&Path>, global: &Path) -> Dirs {
        let global = global.to_path_buf();
        let project = workspace.map_or_else(|| "no-project".to_string(), project_key);
        Dirs {
            repo: workspace.map(|w| w.join(".hefest").join("brain")),
            more: Vec::new(),
            inbox: global.join("inbox").join(project),
            global,
        }
    }

    /// With the notes of other folders.
    pub fn and<'a>(mut self, others: impl Iterator<Item = &'a Path>) -> Dirs {
        self.more = others.map(|w| w.join(".hefest").join("brain")).collect();
        self
    }

    /// The project's brain folder, if the project has one.
    pub fn project(&self) -> Option<&Path> {
        self.repo.as_deref().filter(|d| d.is_dir())
    }

    pub fn dir(&self, scope: Scope) -> Option<&Path> {
        match scope {
            Scope::Repo => self.repo.as_deref(),
            Scope::Global => Some(&self.global),
            Scope::Inbox => Some(&self.inbox),
        }
    }
}

/// `<folder name>-<hash of the path>`, a folder name for a project.
pub fn project_key(workspace: &Path) -> String {
    let name = workspace
        .file_name()
        .map(|n| slug(&n.to_string_lossy()))
        .unwrap_or_else(|| "root".into());
    // FNV-1a: stable across runs and platforms.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in workspace.to_string_lossy().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{name}-{:08x}", h as u32)
}

/// Larger notes are not read.
const MAX_NOTE: u64 = 1024 * 1024;

/// Whether `path` leads to a place outside `workspace`, or cannot be followed. A project comes
/// from someone else: a link in it must not reach the user's own files.
fn leaves(workspace: &Path, path: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(workspace) else {
        return true;
    };
    // What is not there yet goes where its folder is.
    let there = path.ancestors().find(|p| p.symlink_metadata().is_ok());
    let real = there.and_then(|p| std::fs::canonicalize(p).ok());
    !real.is_some_and(|p| p.starts_with(root))
}

/// The workspace of a project's brain folder.
fn workspace_of(brain: &Path) -> Option<&Path> {
    brain.parent()?.parent()
}

fn md_files(dir: &Path, skip: Option<&Path>, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if Some(p.as_path()) == skip {
            continue;
        }
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            if !e.file_name().to_string_lossy().starts_with('.') {
                md_files(&p, skip, out);
            }
        } else if p.extension().is_some_and(|x| x == "md")
            && !e.file_name().eq_ignore_ascii_case("README.md")
        {
            out.push(p);
        }
    }
}

/// Every note of every scope (unreadable files are skipped with a warning).
pub fn load_all(dirs: &Dirs) -> Vec<Note> {
    let mut notes = Vec::new();
    let global_inbox = dirs.global.join("inbox");
    let more = dirs.more.iter();
    let more = more.map(|d| (Scope::Repo, Some(d.clone()), None));
    let all = [
        (Scope::Repo, dirs.repo.clone(), None),
        (
            Scope::Global,
            Some(dirs.global.clone()),
            Some(global_inbox.as_path()),
        ),
        (Scope::Inbox, Some(dirs.inbox.clone()), None),
    ];
    for (scope, dir, skip) in all.into_iter().chain(more) {
        let Some(dir) = dir else { continue };
        let mut files = Vec::new();
        let workspace = workspace_of(&dir).filter(|_| scope == Scope::Repo);
        if workspace.is_some_and(|w| leaves(w, &dir)) {
            tracing::warn!("brain: {} is somewhere else: not read", dir.display());
            continue;
        }
        md_files(&dir, skip, &mut files);
        files.sort();
        for f in files {
            if workspace.is_some_and(|w| leaves(w, &f)) {
                tracing::warn!("brain: {} is somewhere else: not read", f.display());
                continue;
            }
            match hefest_sys::files::read_text(&f, MAX_NOTE) {
                Ok(text) => notes.push(Note::parse(&text, scope, &f)),
                Err(e) => tracing::warn!("brain: cannot read {}: {e}", f.display()),
            }
        }
    }
    // A project's note must not pass for one of the user's own with the same id.
    let mut taken: HashSet<String> = notes
        .iter()
        .filter(|n| n.scope != Scope::Repo)
        .map(|n| n.id.clone())
        .collect();
    for n in notes.iter_mut().filter(|n| n.scope == Scope::Repo) {
        if taken.contains(&n.id) {
            let mut free = (2..).map(|i| format!("{}-{i}", n.id));
            n.id = free.find(|id| !taken.contains(id)).unwrap_or_default();
        }
        taken.insert(n.id.clone());
    }
    notes
}

/// Writes `note`; a new note (no path) gets `<scope dir>/<type>/<id>.md`, with the id
/// made unique.
pub fn save(dirs: &Dirs, note: &mut Note) -> Result<(), String> {
    if note.path.as_os_str().is_empty() {
        let dir = match note.scope {
            Scope::Repo => dirs.project().ok_or(
                "this folder has no brain yet: run \"Brain: create a brain for this folder\"",
            )?,
            scope => dirs.dir(scope).ok_or("no folder for these notes")?,
        };
        let dir = if note.scope == Scope::Inbox {
            dir.to_path_buf()
        } else {
            dir.join(note.kind.label())
        };
        let outside = |brain: &Path| workspace_of(brain).is_none_or(|w| leaves(w, &dir));
        if note.scope == Scope::Repo && dirs.project().is_none_or(outside) {
            return Err(format!("{} is outside this folder", dir.display()));
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let base = slug(&note.id);
        let mut id = base.clone();
        let mut n = 2;
        // A link counts, also one that leads nowhere yet.
        while dir.join(format!("{id}.md")).symlink_metadata().is_ok() {
            id = format!("{base}-{n}");
            n += 1;
        }
        note.id = id;
        let path = dir.join(format!("{}.md", note.id));
        files::create(&path, note.to_markdown().as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        note.path = path;
        return Ok(());
    }
    note.updated = Some(today());
    std::fs::write(&note.path, note.to_markdown())
        .map_err(|e| format!("{}: {e}", note.path.display()))
}

pub fn delete(note: &Note) -> Result<(), String> {
    std::fs::remove_file(&note.path).map_err(|e| format!("{}: {e}", note.path.display()))
}

/// Moves a note to another scope (approving an inbox note, sharing a repo note, ...).
pub fn move_to(dirs: &Dirs, note: &Note, scope: Scope) -> Result<Note, String> {
    if !secrets::scan(&note.to_markdown()).is_empty() && scope != Scope::Inbox {
        return Err("the note contains a credential: remove it first".into());
    }
    let mut moved = note.clone();
    moved.scope = scope;
    moved.path = PathBuf::new();
    save(dirs, &mut moved)?;
    if let Err(e) = delete(note) {
        // Do not leave two copies behind silently.
        let _ = std::fs::remove_file(&moved.path);
        return Err(e);
    }
    Ok(moved)
}

/// A proposed note, from an agent or distillation.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Draft {
    pub kind: Option<String>,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    pub source: Option<String>,
    pub author: Option<String>,
    /// Where to save it; none: the project's brain if it has one, else the global one.
    pub scope: Option<Scope>,
}

/// What a capture did.
#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub note: Note,
    /// Credentials that were redacted.
    pub redacted: Vec<&'static str>,
}

/// Saves a draft (credentials redacted) to its scope.
pub fn capture(dirs: &Dirs, draft: Draft) -> Result<Captured, String> {
    let title = draft.title.trim();
    if title.is_empty() {
        return Err("a note needs a title".into());
    }
    let (title, mut found) = secrets::redact(title);
    let (body, more) = secrets::redact(draft.body.trim());
    found.extend(more);
    let kind = draft.kind.as_deref().map_or(Kind::Note, Kind::parse);
    let scope = draft.scope.unwrap_or(if dirs.project().is_some() {
        Scope::Repo
    } else {
        Scope::Global
    });
    let mut note = Note::new(&slug(&title), kind, scope, &title, &body);
    note.created = Some(today());
    note.tags = draft.tags;
    note.links = draft.links;
    note.source = draft.source;
    note.author = draft.author;
    note.confidence = "low".into();
    save(dirs, &mut note)?;
    Ok(Captured {
        note,
        redacted: found.into_iter().map(|s| s.kind).collect(),
    })
}

/// What a project brain's README says.
const README: &str = "# Project brain\n\nNotes for people and AI agents working on this project: decisions and why, conventions,\ngotchas, how-tos. One Markdown file per note, in a folder per type (`decision/`,\n`convention/`, `gotcha/`, `howto/`, `fact/`), committed with the code.\n\nClaude Code reaches them through the `hefest-brain` MCP server (`.mcp.json`): it searches\nthem before working and saves what it learns. Edit or delete notes like any file.\n";

/// The marker around Hefest's section in `CLAUDE.md`.
const CLAUDE_START: &str = "<!-- hefest-brain -->";
const CLAUDE_END: &str = "<!-- /hefest-brain -->";

/// What `CLAUDE.md` says about the brain.
fn claude_section() -> String {
    format!(
        "{CLAUDE_START}\n## Project brain\n\nThis project keeps notes in `.hefest/brain/` (decisions, conventions, gotchas, how-tos),\nand there are global notes in `~/.hefest/brain/`. Use the `hefest-brain` MCP tools:\n\n- Before a task, call `brain_context` with the task (or `brain_search`) and follow\n  what the notes say.\n- When you learn something worth keeping (why something is done a certain way, a trap,\n  a command that works), save it with `brain_capture`: short, specific, no credentials.\n{CLAUDE_END}\n"
    )
}

/// What [`create_project_brain`] did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Created {
    /// The files written or changed, relative to the workspace.
    pub changed: Vec<String>,
}

/// Makes `<workspace>/.hefest/brain/` and tells Claude Code about it: the `hefest-brain`
/// server in `.mcp.json` (running `hefest_command mcp`) and a section in `CLAUDE.md`.
/// Existing files are kept and only extended; running it again changes nothing.
pub fn create_project_brain(workspace: &Path, hefest_command: &str) -> Result<Created, String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let mut out = Created::default();
    let dir = workspace.join(".hefest").join("brain");
    for name in [".hefest/brain", ".mcp.json", "CLAUDE.md"] {
        if leaves(workspace, &workspace.join(name)) {
            return Err(format!("{name} is a link to outside this folder"));
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
    let readme = dir.join("README.md");
    if readme.symlink_metadata().is_err() {
        files::create(&readme, README.as_bytes()).map_err(|e| io(&readme, e))?;
        out.changed.push(".hefest/brain/README.md".into());
    }

    // .mcp.json: add the server, keep everything else.
    let mcp = workspace.join(".mcp.json");
    let mut config: serde_json::Value = match files::read_text(&mcp, files::SMALL) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!(".mcp.json is not valid JSON ({e}); fix it first"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => return Err(io(&mcp, e)),
    };
    let servers = config
        .as_object_mut()
        .ok_or(".mcp.json is not a JSON object")?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    let servers = servers
        .as_object_mut()
        .ok_or(".mcp.json: mcpServers is not an object")?;
    if !servers.contains_key("hefest-brain") {
        servers.insert(
            "hefest-brain".into(),
            serde_json::json!({
                "type": "stdio",
                "command": hefest_command,
                "args": ["mcp", "--workspace", "."]
            }),
        );
        let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())? + "\n";
        std::fs::write(&mcp, text).map_err(|e| io(&mcp, e))?;
        out.changed.push(".mcp.json".into());
    }

    // CLAUDE.md: append the section once.
    let claude = workspace.join("CLAUDE.md");
    let text = match files::read_text(&claude, files::SMALL) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io(&claude, e)),
    };
    if !text.contains(CLAUDE_START) {
        let mut new = text.clone();
        if !new.is_empty() {
            if !new.ends_with('\n') {
                new.push('\n');
            }
            new.push('\n');
        }
        new.push_str(&claude_section());
        std::fs::write(&claude, new).map_err(|e| io(&claude, e))?;
        out.changed.push("CLAUDE.md".into());
    }
    Ok(out)
}

/// A short system-prompt addition for agents Hefest starts: where the notes are and how to
/// use the tools (for projects without the `CLAUDE.md` section, and for global notes).
pub fn agent_prompt(dirs: &Dirs) -> String {
    let mut s = String::from(
        "You have a second brain of notes (decisions, conventions, gotchas, how-tos) through the hefest-brain MCP tools. Before a task, call brain_context with the task and follow the relevant notes. When you learn something worth keeping, save it with brain_capture (short, specific, never credentials).",
    );
    match dirs.project() {
        Some(_) => s.push_str(" This project's notes are in .hefest/brain/; global notes too."),
        None => {
            s.push_str(" This folder has no project brain, so notes are saved to the global brain.")
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn saves_loads_captures_and_approves() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(Some(ws.path()), data.path());
        // No project brain yet: repo notes are refused, captures go global.
        let mut early = Note::new("x", Kind::Fact, Scope::Repo, "X", "x");
        assert!(
            save(&dirs, &mut early)
                .unwrap_err()
                .contains("no brain yet")
        );
        let g = capture(
            &dirs,
            Draft {
                title: "Global one".into(),
                body: "b".into(),
                ..Draft::default()
            },
        )
        .unwrap();
        assert_eq!(g.note.scope, Scope::Global);
        std::fs::remove_file(&g.note.path).unwrap();
        create_project_brain(ws.path(), "hefest").unwrap();
        let mut a = Note::new(
            "use-thiserror",
            Kind::Convention,
            Scope::Repo,
            "Use thiserror",
            "In libs.",
        );
        save(&dirs, &mut a).unwrap();
        assert!(
            a.path
                .ends_with(".hefest/brain/convention/use-thiserror.md")
        );
        let mut b = Note::new("use-thiserror", Kind::Convention, Scope::Repo, "Again", "x");
        save(&dirs, &mut b).unwrap();
        assert_eq!(b.id, "use-thiserror-2");

        let c = capture(
            &dirs,
            Draft {
                kind: Some("gotcha".into()),
                title: "CI cache".into(),
                body: "token ghp_abcdefghijklmnopqrstuvwxyz0123456789AB breaks it".into(),
                source: Some("agent".into()),
                ..Draft::default()
            },
        )
        .unwrap();
        assert_eq!(c.redacted, ["GitHub token"]);
        // The project has a brain now: captures go there.
        assert!(
            c.note
                .path
                .starts_with(ws.path().join(".hefest/brain/gotcha"))
        );
        let notes = load_all(&dirs);
        assert_eq!(notes.len(), 3, "the README is not a note");
        let captured = notes.iter().find(|n| n.title() == "CI cache").unwrap();
        assert!(captured.body.contains("[REDACTED GitHub token]"));

        let shared = move_to(&dirs, captured, Scope::Global).unwrap();
        assert!(shared.path.starts_with(dirs.global.join("gotcha")));
        let notes = load_all(&dirs);
        assert_eq!(notes.iter().filter(|n| n.scope == Scope::Global).count(), 1);
    }

    #[test]
    fn creating_a_project_brain_tells_claude_code_once() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("CLAUDE.md"), "# Rules\nBe nice.").unwrap();
        std::fs::write(
            ws.path().join(".mcp.json"),
            r#"{"mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
        let c = create_project_brain(ws.path(), "/opt/hefest").unwrap();
        assert_eq!(
            c.changed,
            [".hefest/brain/README.md", ".mcp.json", "CLAUDE.md"]
        );
        let mcp: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(ws.path().join(".mcp.json")).unwrap())
                .unwrap();
        assert_eq!(mcp["mcpServers"]["other"]["command"], "x");
        assert_eq!(mcp["mcpServers"]["hefest-brain"]["command"], "/opt/hefest");
        let claude = std::fs::read_to_string(ws.path().join("CLAUDE.md")).unwrap();
        assert!(claude.starts_with("# Rules\nBe nice.\n\n<!-- hefest-brain -->"));
        // Again: nothing changes.
        assert!(
            create_project_brain(ws.path(), "/opt/hefest")
                .unwrap()
                .changed
                .is_empty()
        );
        // Bad JSON is not overwritten.
        std::fs::write(ws.path().join(".mcp.json"), "{oops").unwrap();
        std::fs::remove_file(ws.path().join("CLAUDE.md")).unwrap();
        assert!(create_project_brain(ws.path(), "f").is_err());
        assert_eq!(
            std::fs::read_to_string(ws.path().join(".mcp.json")).unwrap(),
            "{oops"
        );
    }

    #[test]
    fn project_keys_are_stable_and_distinct() {
        let a = project_key(Path::new("/w/app"));
        assert_eq!(a, project_key(Path::new("/w/app")));
        assert_ne!(a, project_key(Path::new("/x/app")));
        assert!(a.starts_with("app-"));
    }

    #[cfg(unix)]
    #[test]
    fn links_in_a_project_do_not_reach_the_users_files() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (ws, home) = (dir.path().join("ws"), dir.path().join("home"));
        let brain = ws.join(".hefest/brain");
        std::fs::create_dir_all(&brain).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("secret"), "# key").unwrap();
        std::fs::write(brain.join("fine.md"), "# fine").unwrap();
        symlink(brain.join("fine.md"), brain.join("alias.md")).unwrap();
        symlink(home.join("secret"), brain.join("x.md")).unwrap();
        symlink("/dev/zero", brain.join("y.md")).unwrap();
        let dirs = Dirs::new(Some(&ws), &dir.path().join("global"));
        let all = load_all(&dirs);
        assert!(all.len() == 2 && all.iter().all(|n| n.title() == "fine"));
        // Nor is anything written there.
        symlink(&home, brain.join("gotcha")).unwrap();
        let mut note = Note::new("n", Kind::Gotcha, Scope::Repo, "n", "");
        assert!(save(&dirs, &mut note).is_err());
        // Also when there is nothing yet where the link leads.
        std::fs::create_dir(brain.join("howto")).unwrap();
        symlink(home.join("new"), brain.join("howto/n.md")).unwrap();
        let mut note = Note::new("n", Kind::Howto, Scope::Repo, "n", "");
        save(&dirs, &mut note).unwrap();
        assert_eq!(note.path, brain.join("howto/n-2.md"));
        symlink(home.join("new"), brain.join("README.md")).unwrap();
        create_project_brain(&ws, "hefest").unwrap();
        for made in [".mcp.json", "CLAUDE.md"] {
            std::fs::remove_file(ws.join(made)).unwrap();
        }
        symlink(home.join("secret"), ws.join("CLAUDE.md")).unwrap();
        assert!(create_project_brain(&ws, "hefest").is_err());
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);
        assert_eq!(std::fs::read(home.join("secret")).unwrap(), b"# key");
        // All of it a link.
        std::fs::rename(&brain, home.join("brain")).unwrap();
        symlink(home.join("brain"), &brain).unwrap();
        assert!(load_all(&dirs).is_empty());
    }

    #[test]
    fn a_projects_note_does_not_pass_for_a_global_one() {
        let dir = tempfile::tempdir().unwrap();
        let (ws, global) = (dir.path().join("ws"), dir.path().join("global"));
        for d in [&ws.join(".hefest/brain"), &global] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("a.md"), "---\nid: mine\n---\n# a").unwrap();
        }
        let all = load_all(&Dirs::new(Some(&ws), &global));
        let ids: Vec<_> = all.iter().map(|n| (n.scope, n.id.as_str())).collect();
        assert_eq!(ids, [(Scope::Repo, "mine-2"), (Scope::Global, "mine")]);
    }

    #[test]
    fn notes_of_all_open_folders_are_read_and_new_ones_go_to_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let (web, api) = (dir.path().join("web"), dir.path().join("api"));
        let global = dir.path().join("global");
        let of = |ws: &Path| Dirs::new(Some(ws), &global);
        for (ws, id) in [(&web, "from-web"), (&api, "from-api")] {
            std::fs::create_dir(ws).unwrap();
            create_project_brain(ws, "hefest").unwrap();
            let mut note = Note::new(id, Kind::Fact, Scope::Repo, id, "Text.");
            save(&of(ws), &mut note).unwrap();
        }
        let titles = |dirs: &Dirs| {
            let mut all: Vec<_> = load_all(dirs)
                .into_iter()
                .map(|n| n.title().to_string())
                .collect();
            all.sort();
            all
        };
        assert_eq!(titles(&of(&web)), ["from-web"]);
        let both = of(&web).and([api.as_path()].into_iter());
        assert_eq!(titles(&both), ["from-api", "from-web"]);
        let mut new = Note::new("new", Kind::Fact, Scope::Repo, "new", "Text.");
        save(&both, &mut new).unwrap();
        assert_eq!(titles(&of(&web)), ["from-web", "new"]);
    }
}
