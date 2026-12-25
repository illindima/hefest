//! Looks at the agents that run without a window, and at the past conversations. Slow enough to
//! be done apart from what draws, and cheap when nothing changed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use hefest_core::model::agent::{Background, Past};

use crate::follow::{Follow, News};
use crate::live::Keepers;
use crate::{history, names, start};

#[derive(Debug, Default)]
pub struct Watch {
    keepers: Option<Keepers>,
    history: Option<PathBuf>,
    /// What each running agent said so far.
    follows: HashMap<String, (Follow, Option<News>)>,
    /// What each was called.
    names: HashMap<String, String>,
    /// The history as last read: its age and size.
    read: Option<(SystemTime, u64)>,
}

/// What there is now.
#[derive(Debug, Default)]
pub struct Look {
    /// All agents with a keeper, those that are shown in a window too.
    pub running: Vec<Background>,
    /// Those that got another name since the last look, wherever that was given.
    pub renamed: Vec<(String, String)>,
    /// The past conversations, if there is something new about them.
    pub past: Option<Vec<Past>>,
}

impl Watch {
    pub fn new(keepers: Option<Keepers>, history: Option<PathBuf>) -> Self {
        Self {
            keepers,
            history,
            ..Self::default()
        }
    }

    pub fn look(&mut self) -> Look {
        let running = self.running();
        let names = running.iter().map(|b| (b.id.clone(), b.name.clone()));
        let names: HashMap<String, String> = names.collect();
        let old = std::mem::take(&mut self.names);
        let new = |(id, name): &(&String, &String)| old.get(*id).is_some_and(|o| o != *name);
        let renamed = names.iter().filter(new);
        let renamed = renamed
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect();
        self.names = names;
        Look {
            running,
            renamed,
            past: self.past(),
        }
    }

    fn running(&mut self) -> Vec<Background> {
        let Some(keepers) = &self.keepers else {
            return Vec::new();
        };
        let mut old = std::mem::take(&mut self.follows);
        let mut out = Vec::new();
        for (id, record) in keepers.list() {
            let events = || start::events(&keepers.folder(&id));
            let known = old.remove(&id).map(|(mut follow, mut last)| {
                for mut news in follow.news() {
                    let before = last.take();
                    if let Some(before) = before {
                        news.session = news.session.or(before.session);
                        if before.status == news.status {
                            news.at = before.at;
                        }
                    }
                    last = Some(news);
                }
                (follow, last)
            });
            let (follow, last) = known.unwrap_or_else(|| Follow::join(events()));
            let name = follow.name.clone();
            let name = name.filter(|_| names::stand_in(&record.program, &record.name));
            out.push(Background {
                program: record.program,
                name: name.unwrap_or(record.name),
                folder: record.folder,
                session: last.as_ref().and_then(|n| n.session.clone()),
                status: last.as_ref().map(|n| n.status),
                detail: last.as_ref().map_or(String::new(), |n| n.detail.clone()),
                since: last.as_ref().map_or(record.started, |n| n.at),
                request: None,
                id: id.clone(),
            });
            self.follows.insert(id, (follow, last));
        }
        out
    }

    fn past(&mut self) -> Option<Vec<Past>> {
        let file = self.history.as_ref()?;
        let about = std::fs::metadata(file).ok()?;
        let now = (about.modified().ok()?, about.len());
        if self.read == Some(now) {
            return None;
        }
        self.read = Some(now);
        Some(history::read(file))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::AgentStatus;
    use std::io::Write;

    #[test]
    fn it_says_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let keepers = Keepers::new(dir.path(), "hefest".into());
        let file = history::file(dir.path());
        let mut watch = Watch::new(Some(keepers.clone()), Some(file.clone()));
        let look = watch.look();
        assert!(look.running.is_empty() && look.past.is_none());

        let id = keepers.make().unwrap();
        let _lock = crate::live::pretend(&keepers.folder(&id), "claude", "claude 1");
        let look = watch.look();
        assert_eq!(look.running[0].name, "claude 1");
        assert_eq!(look.running[0].status, None);
        let mut events = std::fs::File::create(start::events(&keepers.folder(&id))).unwrap();
        let mut say = |line: &str| {
            writeln!(events, "{line}").unwrap();
            watch.look()
        };
        let look = say(
            r#"{"hook_event_name":"UserPromptSubmit","prompt":"mend it","session_id":"s","at":7}"#,
        );
        assert_eq!(look.renamed, [(id.clone(), "Mend it".to_string())]);
        let mut look = say(r#"{"hook_event_name":"PreToolUse","tool_name":"Read","at":9}"#);
        assert_eq!(look.renamed, []);
        let now = look.running.remove(0);
        assert_eq!((now.name.as_str(), now.since), ("Mend it", 7));
        assert_eq!(now.session.as_deref(), Some("s"));
        let now = say(r#"{"hook_event_name":"Stop","at":12}"#)
            .running
            .remove(0);
        assert_eq!((now.status, now.since), (Some(AgentStatus::Done), 12));

        history::asked(&file, "claude", dir.path(), "s", "mend it");
        assert_eq!(watch.look().past.unwrap().len(), 1);
        assert!(watch.look().past.is_none());
    }
}
