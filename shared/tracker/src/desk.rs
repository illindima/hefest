//! What both versions of Hefest do with tickets: which sources there are, reading one, and
//! connecting trackers.

use std::path::{Path, PathBuf};

use hefest_core::config::{Connection, Source, Trackers};
use hefest_core::model::ticket::Ticket;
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
    home: Option<PathBuf>,
}

impl Desk {
    pub fn new(config_dir: &Path, data_dir: &Path) -> Desk {
        Desk {
            trackers: config_dir.join(Trackers::FILE),
            tokens: tokens::file(data_dir),
            home: std::env::home_dir(),
        }
    }

    pub fn trackers_file(&self) -> &Path {
        &self.trackers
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

    #[test]
    fn a_folder_always_has_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let desk = Desk::new(&dir.path().join("config"), &dir.path().join("data"));
        let open = [dir.path().to_path_buf()];
        let (sources, wrong) = desk.sources(&open);
        assert_eq!((sources.len(), wrong), (1, None));
        assert_eq!(desk.tracker(&sources[0]).unwrap().list(), Ok(Vec::new()));
        std::fs::create_dir(dir.path().join("config")).unwrap();
        std::fs::write(desk.trackers_file(), "trackers: 5").unwrap();
        let (sources, wrong) = desk.sources(&open);
        assert_eq!(sources.len(), 1);
        assert!(wrong.unwrap().contains("trackers.yaml"));
    }
}
