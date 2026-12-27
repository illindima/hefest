//! What both versions of Hefest do with tickets: which sources there are, reading one, and
//! connecting trackers.

use std::path::{Path, PathBuf};

use hefest_core::config::{Connection, Source, Trackers};
use hefest_core::model::ticket::{Draft, Ticket, TicketAt};
use hefest_sys::files;

use crate::own::Own;
use crate::{Tracker, connect, tokens};

/// What reads and changes a source. Without a desk there are only the folders' own.
pub fn tracker(desk: Option<&Desk>, source: &Source) -> Result<Box<dyn Tracker>, String> {
    match (desk, source) {
        (Some(desk), source) => desk.tracker(source),
        (None, Source::Own(folder)) => Ok(Box::new(Own::new(folder))),
        (None, Source::Tracker(_)) => Err("There is no folder to keep trackers in".into()),
    }
}

/// A source, and its tickets if they are the project's own: those are read at once, while a tracker
/// is asked later.
pub type Listed = (Source, Option<Result<Vec<Ticket>, String>>);

/// Every source of the open `folders`, and what is wrong with the file that names the trackers.
pub fn look(desk: Option<&Desk>, folders: Vec<PathBuf>) -> (Vec<Listed>, Option<String>) {
    let (sources, wrong) = match desk {
        Some(desk) => desk.sources(&folders),
        None => (folders.into_iter().map(Source::Own).collect(), None),
    };
    let read = |source: Source| {
        let own = match &source {
            Source::Own(folder) => Some(Own::new(folder).list()),
            Source::Tracker(_) => None,
        };
        (source, own)
    };
    (sources.into_iter().map(read).collect(), wrong)
}

/// Where the trackers and their tokens are noted.
#[derive(Debug, Clone)]
pub struct Desk {
    trackers: PathBuf,
    tokens: PathBuf,
    drafts: PathBuf,
    home: Option<PathBuf>,
}

impl Desk {
    pub fn new(config_dir: &Path, data_dir: &Path) -> Desk {
        Desk {
            trackers: config_dir.join(Trackers::FILE),
            tokens: tokens::file(data_dir),
            drafts: data_dir.join("drafts"),
            home: std::env::home_dir(),
        }
    }

    pub fn trackers_file(&self) -> &Path {
        &self.trackers
    }

    /// Where the files are that stand for a tracker's descriptions, for editors of files.
    pub fn drafts(&self) -> &Path {
        &self.drafts
    }

    /// Writes such a file. What an earlier one says that was perhaps never sent stays beside it.
    pub fn write_draft(&self, at: &TicketAt, draft: &Draft) -> Result<PathBuf, String> {
        let name = format!("{} {}", at.source.name(), at.ticket.key);
        let plain = |c: char| if c.is_alphanumeric() { c } else { '-' };
        let name: String = name.chars().map(plain).collect();
        let path = self.drafts.join(format!("{name}.md"));
        let failed = |e: std::io::Error| format!("{}: {e}", path.display());
        files::private_dir(&self.drafts).map_err(failed)?;
        let text = draft.file();
        match files::read_text(&path, files::SMALL) {
            Ok(old) if old != text => {
                let before = self.drafts.join(format!("{name}-before.md"));
                std::fs::rename(&path, before).map_err(failed)?;
            }
            _ => {}
        }
        files::write_private(&path, text.as_bytes()).map_err(failed)?;
        Ok(path)
    }

    fn read(&self) -> Result<(Trackers, Vec<String>), String> {
        match files::read_text(&self.trackers, files::SMALL) {
            Ok(text) => {
                Trackers::from_yaml(&text).map_err(|e| format!("{}: {e}", self.trackers.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(format!("{}: {e}", self.trackers.display())),
        }
    }

    /// What to show with these folders open, and what is wrong with the file of trackers.
    pub fn sources(&self, open: &[PathBuf]) -> (Vec<Source>, Option<String>) {
        let (trackers, wrong) = match self.read() {
            Ok((t, warnings)) => (t, warnings.into_iter().next()),
            Err(e) => (Trackers::default(), Some(e)),
        };
        (trackers.sources(open, self.home.as_deref()), wrong)
    }

    pub fn tracker(&self, source: &Source) -> Result<Box<dyn Tracker>, String> {
        match source {
            Source::Own(folder) => Ok(Box::new(Own::new(folder))),
            Source::Tracker(to) => {
                let token = tokens::find(&self.tokens, to).unwrap_or_default();
                connect(to, &token)
            }
        }
    }

    /// Asks the tracker with this token, and notes both if it answers. Returns its name.
    pub fn connect(&self, to: Connection, token: &str) -> Result<String, String> {
        connect(&to, token)?.list()?;
        let (mut all, _) = self.read()?;
        tokens::keep(&self.tokens, &to, Some(token))?;
        let name = all.add(to);
        self.write(&all)?;
        Ok(name)
    }

    /// Takes a tracker off, with its token.
    pub fn drop(&self, tracker: &Connection) -> Result<(), String> {
        let (mut all, _) = self.read()?;
        all.trackers.retain(|c| c != tracker);
        tokens::keep(&self.tokens, tracker, None)?;
        self.write(&all)
    }

    fn write(&self, all: &Trackers) -> Result<(), String> {
        let text = all.to_yaml().map_err(|e| e.to_string())?;
        files::write_private(&self.trackers, text.as_bytes())
            .map_err(|e| format!("{}: {e}", self.trackers.display()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::model::ticket::Markup;

    #[test]
    fn a_folder_always_has_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let desk = Desk::new(&dir.path().join("config"), &dir.path().join("data"));
        let open = [dir.path().to_path_buf()];
        let (sources, wrong) = desk.sources(&open);
        assert_eq!((sources.len(), wrong), (1, None));
        assert_eq!(desk.tracker(&sources[0]).unwrap().list(), Ok(Vec::new()));

        let at = TicketAt {
            source: sources[0].clone(),
            ticket: Box::new(Ticket {
                key: "../#7".into(),
                ..Ticket::default()
            }),
        };
        let draft = Draft::written("Cart", "", Markup::Markdown);
        let path = desk.write_draft(&at, &draft).unwrap();
        assert_eq!(path.parent(), Some(desk.drafts()));
        std::fs::write(&path, "# Cart\n\nNever sent\n").unwrap();
        assert_eq!(desk.write_draft(&at, &draft), Ok(path.clone()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), draft.file());
        let before = path.with_file_name(format!(
            "{}-before.md",
            path.file_stem().unwrap().to_string_lossy()
        ));
        assert!(std::fs::read_to_string(before).unwrap().contains("Never"));

        std::fs::create_dir(dir.path().join("config")).unwrap();
        std::fs::write(desk.trackers_file(), "trackers: 5").unwrap();
        let (sources, wrong) = desk.sources(&open);
        assert_eq!(sources.len(), 1);
        assert!(wrong.unwrap().contains("trackers.yaml"));
    }
}
