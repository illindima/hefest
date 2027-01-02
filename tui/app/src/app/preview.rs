//! Previews: reading their files off the UI thread, and painting the pages that are seen.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hefest_core::PaneId;
use hefest_core::model::preview::Preview;
use hefest_preview::{About, MOST_BYTES, Picture, Reader, markdown};
use hefest_sys::outside;
use hefest_tui_state::{Action, StatusLevel};
use hefest_tui_view::{Go, PaneMsg, PreviewDoc, PreviewMsg};

use super::App;
use crate::services::AppMsg;

/// What came back for a preview. An answer with another `turn` than its pane has is late.
#[derive(Debug)]
pub struct PreviewReply {
    pane: PaneId,
    turn: u64,
    got: Got,
}

#[derive(Debug)]
enum Got {
    Text(PreviewDoc),
    Pages(Arc<Mutex<Reader>>, About),
    Painted {
        page: usize,
        width: u32,
        picture: Picture,
    },
    Failed(String),
}

#[derive(Debug, Default)]
pub struct Previews {
    shown: HashMap<PaneId, Shown>,
    turn: u64,
}

#[derive(Debug)]
struct Shown {
    path: PathBuf,
    kind: Preview,
    turn: u64,
    reader: Option<Arc<Mutex<Reader>>>,
    /// Reading or painting: one thing at a time.
    busy: bool,
    /// The version of the open document it shows; none: what is in the file.
    version: Option<u64>,
    /// The file changed since it was read.
    old: bool,
}

impl App {
    /// Shows a file in a preview pane, from `line` on.
    pub(super) fn open_preview(&mut self, pane: PaneId, path: PathBuf, line: Option<usize>) {
        let Some(kind) = Preview::of(&path) else {
            let error = "it is neither a picture, a PDF, Markdown nor a web page".into();
            return self.send_to(pane, PaneMsg::LoadFailed { path, error });
        };
        // Where the text beside it is.
        let line = line.or_else(|| {
            let mut places = self.panes.iter().filter_map(|(_, p)| p.location());
            places.find(|l| l.0 == path).map(|l| l.1)
        });
        let known = self.previews.shown.get(&pane);
        if known.is_none_or(|s| s.path != path) {
            let open = PreviewMsg::Open {
                path: path.clone(),
                kind,
            };
            self.send_to(pane, PaneMsg::Preview(open));
            let shown = Shown {
                path,
                kind,
                turn: 0,
                reader: None,
                busy: false,
                version: None,
                old: true,
            };
            self.previews.shown.insert(pane, shown);
        }
        // A web page is laid out anew: its lines are not those of the file.
        if let Some(line) = line.filter(|_| kind != Preview::Html) {
            self.send_to(pane, PaneMsg::Preview(PreviewMsg::Go(Go::Line(line))));
        }
        self.tend_previews();
    }

    pub(super) fn forget_preview(&mut self, pane: PaneId) {
        self.previews.shown.remove(&pane);
    }

    /// Files changed on disk (`None`: any may have).
    pub(super) fn previews_changed(&mut self, path: Option<&Path>) {
        for s in self.previews.shown.values_mut() {
            s.old |= path.is_none_or(|p| p == s.path);
        }
        self.tend_previews();
    }

    /// Reads what changed and paints what is seen. Cheap when there is nothing to do: it runs
    /// after every frame.
    pub(super) fn tend_previews(&mut self) {
        let App {
            previews,
            docs,
            panes,
            msg_tx,
            agents,
            ..
        } = self;
        for (pane, s) in previews.shown.iter_mut().filter(|(_, s)| !s.busy) {
            let doc = docs.get(&s.path).filter(|_| s.kind.is_text());
            let version = doc.as_ref().map(|d| d.borrow().version());
            let (pane, tx) = (*pane, msg_tx.clone());
            if version != s.version || (s.old && version.is_none()) || s.turn == 0 {
                previews.turn += 1;
                (s.turn, s.version, s.old, s.busy) = (previews.turn, version, false, true);
                let text = doc.map(|d| d.borrow().text().clone());
                let (turn, kind, path) = (s.turn, s.kind, s.path.clone());
                let hefest = agents.host.hefest.clone();
                tokio::task::spawn_blocking(move || {
                    let bytes = match text {
                        Some(text) => Ok(text.to_string().into_bytes()),
                        None => {
                            hefest_sys::files::read(&path, MOST_BYTES).map_err(|e| e.to_string())
                        }
                    };
                    let got = bytes.and_then(|b| read(&hefest, kind, &b));
                    let got = got.unwrap_or_else(Got::Failed);
                    let _ = tx.send(AppMsg::Preview(PreviewReply { pane, turn, got }));
                });
                continue;
            }
            let wants = panes.get(pane).and_then(|p| p.wants_page());
            if let (Some((page, width)), Some(reader)) = (wants, s.reader.clone()) {
                s.busy = true;
                let turn = s.turn;
                tokio::task::spawn_blocking(move || {
                    let got = reader
                        .lock()
                        .map_err(|e| e.to_string())
                        .and_then(|mut r| r.paint(page, width));
                    let got = got.map(|mut picture| {
                        picture.on_checks((width / 24).max(4));
                        Got::Painted {
                            page,
                            width,
                            picture,
                        }
                    });
                    let got = got.unwrap_or_else(Got::Failed);
                    let _ = tx.send(AppMsg::Preview(PreviewReply { pane, turn, got }));
                });
            }
        }
    }

    pub(super) fn on_preview(&mut self, reply: PreviewReply) {
        let PreviewReply { pane, turn, got } = reply;
        let Some(s) = self.previews.shown.get_mut(&pane) else {
            return;
        };
        if s.turn != turn {
            return;
        }
        s.busy = false;
        let msg = match got {
            Got::Text(doc) => PaneMsg::Preview(PreviewMsg::Text(Arc::new(doc))),
            Got::Pages(reader, about) => {
                s.reader = Some(reader);
                PaneMsg::Preview(PreviewMsg::Pages(about.pages))
            }
            Got::Painted {
                page,
                width,
                picture,
            } => PaneMsg::Preview(PreviewMsg::Painted {
                page,
                width,
                picture,
            }),
            Got::Failed(error) => {
                s.reader = None;
                let path = s.path.clone();
                PaneMsg::LoadFailed { path, error }
            }
        };
        self.send_to(pane, msg);
    }

    /// A link in a preview was chosen. Only the web and files of this folder are gone to.
    pub(super) fn follow_link(&mut self, pane: PaneId, link: &str) {
        if outside::is_web(link) {
            return self.open_outside(link.as_ref(), link);
        }
        let Some(from) = self.previews.shown.get(&pane).map(|s| s.path.clone()) else {
            return;
        };
        let folder = from.parent().unwrap_or(&from);
        let place = self.index.places().of(&from);
        let root = place.map_or(folder, |p| &p.path);
        let Some((path, heading)) = markdown::beside(&from, root, link) else {
            let said = format!("{link} leads out of this folder");
            return self.set_status(said, StatusLevel::Warn);
        };
        let go = || PaneMsg::Preview(PreviewMsg::Go(Go::Heading(heading.clone())));
        if path == from {
            return self.send_to(pane, go());
        }
        if !path.is_file() {
            let said = match path.is_dir() {
                true => format!("{link} is a folder"),
                false => format!("There is no {link}"),
            };
            return self.set_status(said, StatusLevel::Warn);
        }
        // From one text to the next, as in a browser.
        if Preview::of(&path) != Some(Preview::Markdown) {
            return self.dispatch(Action::OpenFile { path, line: None });
        }
        self.dispatch(Action::OpenPreview(path));
        if !heading.is_empty() {
            self.send_to(self.state.focused(), go());
        }
    }

    pub(super) fn preview_outside(&mut self, pane: PaneId) {
        if let Some(path) = self.previews.shown.get(&pane).map(|s| s.path.clone()) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.open_outside(path.as_os_str(), &name);
        }
    }

    fn open_outside(&mut self, what: &OsStr, name: &str) {
        match outside::open(what) {
            Ok(()) => self.set_status(format!("Opened {name}"), StatusLevel::Info),
            Err(e) => self.set_status(format!("Cannot open {name}: {e}"), StatusLevel::Error),
        }
    }
}

fn read(hefest: &Path, kind: Preview, bytes: &[u8]) -> Result<Got, String> {
    if kind == Preview::Markdown {
        return PreviewDoc::new(&String::from_utf8_lossy(bytes)).map(Got::Text);
    }
    // A terminal cannot show it as a browser does: it gets what the page says.
    if kind == Preview::Html {
        let text = Reader::text(hefest, bytes)?;
        return PreviewDoc::new(&text).map(Got::Text);
    }
    let (reader, about) = Reader::open(hefest, kind, bytes)?;
    Ok(Got::Pages(Arc::new(Mutex::new(reader)), about))
}
