//! The project's own tickets: Markdown files in `.hefest/tasks/`, committed with the code. A
//! worktree has its own copy, so an agent that finishes one says so on its branch, and the
//! merge says it to everybody.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use hefest_core::model::note::{civil, slug};
use hefest_core::model::ticket::{Detail, Draft, Move, Stage, Ticket};
use hefest_sys::files::{self, TMP_SUFFIX, leaves};

use crate::Tracker;

/// Larger ones are not read, nor more of them.
const LARGE: u64 = 256 * 1024;
const MANY: usize = 2000;

pub fn folder(project: &Path) -> PathBuf {
    project.join(".hefest").join("tasks")
}

#[derive(Debug, Clone)]
pub struct Own {
    project: PathBuf,
}

fn today() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    civil(now.map_or(0, |d| (d.as_secs() / 86_400) as i64))
}

impl Own {
    pub fn new(project: &Path) -> Own {
        Own {
            project: project.into(),
        }
    }

    /// The file of one. Its name comes from a list that was read here, but also from agents.
    pub fn file(&self, key: &str) -> Result<PathBuf, String> {
        let plain = !key.is_empty()
            && !key.starts_with('.')
            && !key.contains(|c: char| "/\\:".contains(c) || c.is_control());
        let path = folder(&self.project).join(format!("{key}.md"));
        if !plain || leaves(&self.project, &path) {
            return Err(format!("There is no task {key} here"));
        }
        Ok(path)
    }

    fn read(&self, key: &str) -> Result<(PathBuf, String), String> {
        let path = self.file(key)?;
        let text = files::read_text(&path, LARGE);
        let text = text.map_err(|e| format!("{}: {e}", path.display()))?;
        Ok((path, text))
    }

    fn put(path: &Path, text: &str) -> Result<(), String> {
        let write = || {
            let tmp = files::temp_beside(path, text.as_bytes())?;
            std::fs::rename(&tmp, path).inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
        };
        write().map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn delete(&self, key: &str) -> Result<(), String> {
        let path = self.file(key)?;
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Tracker for Own {
    fn list(&self) -> Result<Vec<Ticket>, String> {
        let dir = folder(&self.project);
        if leaves(&self.project, &dir) {
            return Ok(Vec::new());
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut all: Vec<Ticket> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "md"))
            .filter(|p| !p.to_string_lossy().ends_with(TMP_SUFFIX))
            .take(MANY)
            .filter_map(|p| {
                let key = p.file_stem()?.to_str()?;
                // Not those that people put there to explain the folder.
                if key.eq_ignore_ascii_case("readme") {
                    return None;
                }
                let (path, text) = self.read(key).ok()?;
                Some(Ticket::parse(&text, &path))
            })
            .collect();
        all.sort_by(|a, b| b.updated.cmp(&a.updated).then(a.key.cmp(&b.key)));
        Ok(all)
    }

    fn open(&self, ticket: &Ticket) -> Result<Detail, String> {
        let (path, text) = self.read(&ticket.id)?;
        let ticket = Ticket::parse(&text, &path);
        let others = Stage::ALL.into_iter().filter(|s| *s != ticket.stage);
        Ok(Detail {
            moves: others.map(Move::plain).collect(),
            draft: Some(Draft::of(&ticket)),
            ticket,
        })
    }

    fn create(&self, title: &str, body: &str) -> Result<Ticket, String> {
        let dir = folder(&self.project);
        if leaves(&self.project, &dir) {
            return Err(format!("{} is outside this folder", dir.display()));
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let base = match slug(title) {
            // On Windows and a Mac it is the README.
            name if name == "readme" => "readme-task".into(),
            name => name,
        };
        let mut ticket = Ticket {
            title: title.trim().into(),
            body: body.trim().into(),
            updated: Some(today()),
            ..Ticket::default()
        };
        for n in 1..1000 {
            let key = match n {
                1 => base.clone(),
                n => format!("{base}-{n}"),
            };
            let path = dir.join(format!("{key}.md"));
            match files::create(&path, ticket.to_markdown().as_bytes()) {
                Ok(()) => {
                    ticket.key = key;
                    return Ok(Ticket::parse(&ticket.to_markdown(), &path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err("There are too many tasks of that name".into())
    }

    fn set(&self, ticket: &Ticket, to: &Move) -> Result<(), String> {
        let (path, text) = self.read(&ticket.id)?;
        Own::put(&path, &Ticket::with_stage(&text, to.stage, &today()))
    }

    fn write(&self, ticket: &Ticket, new: &Draft) -> Result<(), String> {
        let (path, text) = self.read(&ticket.id)?;
        Own::put(&path, &Ticket::with_text(&text, new, &today()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::model::ticket::Markup;

    #[test]
    fn a_ticket_from_its_making_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let own = Own::new(dir.path());
        assert_eq!(own.list(), Ok(Vec::new()));
        let t = own
            .create("Cart forgets items", "After signing in")
            .unwrap();
        assert_eq!(t.key, "cart-forgets-items");
        assert_eq!(
            own.create("Cart: forgets items", "").unwrap().key,
            "cart-forgets-items-2"
        );
        let detail = own.open(&t).unwrap();
        assert_eq!(detail.moves.len(), 2);
        own.set(&t, &Move::plain(Stage::Done)).unwrap();
        let old = own.open(&t).unwrap().draft.unwrap();
        let mut new = old.clone();
        new.body.push_str("\n\nIt was the cookie");
        new.title = "Cart forgets".into();
        own.change(&t, &old, &new).unwrap();
        // Saved twice is no harm, over the words of somebody else it is.
        own.change(&t, &old, &new).unwrap();
        let late = Draft::written("Cart", "", Markup::Markdown);
        assert!(own.change(&t, &old, &late).unwrap_err().contains("else"));
        assert!(own.change(&t, &new, &Draft::default()).is_err());
        let t = own.open(&t).unwrap().ticket;
        assert_eq!((t.stage, t.title.as_str()), (Stage::Done, "Cart forgets"));
        assert_eq!(t.key, "cart-forgets-items", "its worktree is named so");
        assert_eq!(t.body, "After signing in\n\nIt was the cookie");
        std::fs::write(folder(dir.path()).join("README.md"), "About").unwrap();
        assert_eq!(own.list().unwrap().len(), 2);
        own.delete(&t.key).unwrap();
        assert_eq!(own.list().unwrap().len(), 1);
    }

    #[test]
    fn names_do_not_lead_out_of_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(dir.path().join("secret.md"), "secret").unwrap();
        let own = Own::new(&project);
        for bad in ["../../../secret", "", ".hidden", "a/b", "c:x"] {
            assert!(own.file(bad).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            std::fs::create_dir(project.join(".hefest")).unwrap();
            std::os::unix::fs::symlink(dir.path(), folder(&project)).unwrap();
            assert_eq!(own.list(), Ok(Vec::new()));
            assert!(own.create("New", "").is_err());
            assert!(own.file("secret").is_err());
        }
    }
}
