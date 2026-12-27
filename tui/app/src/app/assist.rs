//! Suggestions while typing and what a name is: the editor's questions to language servers,
//! and their answers.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hefest_core::model::assist::More;
use hefest_core::{PaneId, PaneKind};
use hefest_editor::complete::{Accepted, Ask};
use hefest_lsp::position::unit_col;
use hefest_lsp::{Answer, Client, Pos, suggest};
use hefest_tui_state::{Mode, StatusLevel};
use hefest_tui_view::{PaneMsg, Wish};

use super::App;
use super::lsp::Asked;

/// How long the pointer rests on a name before it is asked about.
const REST: Duration = Duration::from_millis(400);
/// How long a server has. Its first answer may take a while: it reads the project then.
const TIME: Duration = Duration::from_secs(10);

/// The list a suggestion is on: the editor and the question it answers.
pub(super) type Of = (PaneId, u64);

/// What the servers said last.
#[derive(Debug, Default)]
pub(super) struct Offered {
    of: Option<Of>,
    /// The suggestions by their number: which server knows them, and as what.
    items: Vec<(String, serde_json::Value)>,
    /// One of them is being asked about.
    telling: bool,
}

/// Where a server is asked about: a line, a char column in it and the line's text.
fn spot(text: &str, (line, col): (usize, usize), client: &Client) -> Pos {
    Pos {
        line: u32::try_from(line).unwrap_or(u32::MAX),
        character: unit_col(text, col, client.encoding()),
    }
}

impl App {
    /// Does what an editor asked for.
    pub(super) fn grant_wishes(&mut self, pane: PaneId) {
        let wishes = self.panes.get_mut(pane).map(|p| p.take_wishes());
        for wish in wishes.unwrap_or_default() {
            match wish {
                Wish::Suggest(ask) => self.ask_suggestions(pane, ask),
                Wish::Tell(id) => self.ask_more(pane, id, None),
                Wish::Accepted(done) => self.ask_more(pane, done.id, Some(done)),
                Wish::Info { at, by_key } => self.ask_info(pane, at, by_key),
            }
        }
    }

    /// The file an editor shows, and one line of it.
    fn line_of(&self, pane: PaneId, line: usize) -> Option<(PathBuf, String)> {
        let doc = self.panes.get(pane)?.doc()?.borrow();
        let text = doc.text().get_line(line)?.to_string();
        Some((doc.path.clone()?, text))
    }

    /// Reads any line of what an editor shows.
    fn text_of(&self, pane: PaneId) -> ropey::Rope {
        let doc = self.panes.get(pane).and_then(|p| p.doc());
        doc.map(|d| d.borrow().text().clone()).unwrap_or_default()
    }

    fn ask_suggestions(&mut self, pane: PaneId, ask: Ask) {
        self.sync_lsp();
        let Some((path, line)) = self.line_of(pane, ask.at.0) else {
            return;
        };
        let suits =
            |c: &Client| c.can_complete() && ask.sign.is_none_or(|s| c.triggers().contains(s));
        let ids = self.lsp.ids(&path, suits);
        if ids.is_empty() {
            self.offer(pane, ask, Vec::new(), false);
        }
        for id in ids {
            let asked = Asked::Suggestions {
                pane,
                server: id.clone(),
                ask,
                line: line.clone(),
            };
            let token = self.asking(asked, TIME);
            if let Some(client) = self.lsp.client(&id) {
                client.complete(token, &path, spot(&line, ask.at, client), ask.sign);
            }
        }
    }

    fn offer(
        &mut self,
        pane: PaneId,
        ask: Ask,
        items: Vec<hefest_core::model::assist::Suggestion>,
        incomplete: bool,
    ) {
        let number = ask.number;
        self.send_to(
            pane,
            PaneMsg::Suggestions {
                number,
                items,
                incomplete,
            },
        );
        self.grant_wishes(pane);
    }

    pub(super) fn on_suggestions(
        &mut self,
        pane: PaneId,
        server: String,
        ask: Ask,
        line: &str,
        answer: Answer,
    ) {
        let waits = self
            .panes
            .get(pane)
            .is_some_and(|p| p.waits_for(ask.number));
        if !waits {
            return;
        }
        let (encoding, incomplete, raw) = match answer {
            Answer::Suggestions(encoding, incomplete, raw) => (encoding, incomplete, raw),
            _ => (Default::default(), false, Vec::new()),
        };
        let tells = self.lsp.client(&server).is_some_and(Client::can_tell);
        let of = Some((pane, ask.number));
        if self.lsp.offered.of != of {
            self.lsp.offered.of = of;
            self.lsp.offered.items.clear();
        }
        let first = self.lsp.offered.items.len();
        let text = self.text_of(pane);
        let lines = |n: usize| text.get_line(n).map_or(String::new(), |l| l.to_string());
        let items = raw.iter().enumerate();
        let items = items
            .map(|(i, r)| r.suggestion(first + i, encoding, (line, ask.at.1), tells, &lines))
            .collect();
        let known = raw.into_iter().map(|r| (server.clone(), r.item));
        self.lsp.offered.items.extend(known);
        self.offer(pane, ask, items, incomplete);
    }

    /// Asks the server of suggestion `id` for all there is to say about it; `done` when it is
    /// in the text already.
    fn ask_more(&mut self, pane: PaneId, id: usize, done: Option<Accepted>) {
        // One at a time: whoever holds an arrow key passes many.
        if done.is_none() && self.lsp.offered.telling {
            return;
        }
        let Some(of) = self.lsp.offered.of.filter(|o| o.0 == pane) else {
            return;
        };
        let Some((server, item)) = self.lsp.offered.items.get(id).cloned() else {
            return;
        };
        self.lsp.offered.telling |= done.is_none();
        let token = self.asking(Asked::More { of, id, done }, TIME);
        if let Some(client) = self.lsp.client(&server) {
            client.tell(token, &item);
        }
    }

    pub(super) fn on_more(&mut self, of: Of, id: usize, done: Option<Accepted>, answer: Answer) {
        let text = self.text_of(of.0);
        let lines = |n: usize| text.get_line(n).map_or(String::new(), |l| l.to_string());
        let more = match answer {
            Answer::More(encoding, item) => suggest::more_of(&item, encoding, "", &lines),
            // Not asked again.
            _ => More {
                known: true,
                ..More::default()
            },
        };
        let msg = match done {
            Some(done) => PaneMsg::Finish(done, more),
            None => {
                self.lsp.offered.telling = false;
                // Of a list that is gone: only the next one may be asked about now.
                let same = self.lsp.offered.of == Some(of);
                PaneMsg::More(same.then_some((id, more)))
            }
        };
        self.send_to(of.0, msg);
        self.grant_wishes(of.0);
    }

    /// Asks what the name at a char is.
    fn ask_info(&mut self, pane: PaneId, at: usize, by_key: bool) {
        self.sync_lsp();
        let text = self.text_of(pane);
        let line = text.char_to_line(at.min(text.len_chars()));
        let col = at.saturating_sub(text.line_to_char(line));
        let Some((path, text)) = self.line_of(pane, line) else {
            return;
        };
        let ids = self.lsp.ids(&path, Client::can_hover);
        if ids.is_empty() && by_key {
            self.set_status(
                "No language server here says what a name is, or it is still starting",
                StatusLevel::Info,
            );
        }
        let left = Rc::new(Cell::new(ids.len()));
        for id in ids {
            let asked = Asked::Info {
                pane,
                at,
                by_key,
                left: left.clone(),
            };
            let token = self.asking(asked, TIME);
            if let Some(client) = self.lsp.client(&id) {
                client.hover(token, &path, spot(&text, (line, col), client));
            }
        }
    }

    pub(super) fn on_info(
        &mut self,
        pane: PaneId,
        at: usize,
        by_key: bool,
        left: &Cell<usize>,
        answer: Answer,
    ) {
        left.set(left.get().saturating_sub(1));
        let said = match answer {
            Answer::Hover(said) => said,
            _ => Vec::new(),
        };
        self.send_to(pane, PaneMsg::Info { at, by_key, said });
        let shown = self.panes.get(pane).is_some_and(|p| p.shows_info());
        if by_key && left.get() == 0 && !shown {
            self.set_status("Nothing is known about this name", StatusLevel::Info);
        }
    }

    // ---- the pointer -------------------------------------------------------------------

    /// The pointer moved with no button held. Whether the screen changes.
    pub(super) fn pointer_moved(&mut self, x: u16, y: u16) -> bool {
        let pane = self.layout.pane_at(x, y);
        let editor = pane.filter(|p| self.state.kind_of(*p) == Some(PaneKind::Editor));
        self.rest = editor.map(|pane| (Instant::now() + REST, pane, x, y));
        let mut changed = false;
        for (id, p) in self.panes.iter_mut() {
            // The others see it far away: what they show goes.
            let at = if Some(id) == editor {
                (x, y)
            } else {
                (u16::MAX, u16::MAX)
            };
            changed |= p.pointed(at.0, at.1, false);
        }
        changed
    }

    /// The pointer stayed where it is for a while.
    pub(super) fn pointer_rests(&mut self) -> bool {
        let Some((_, pane, x, y)) = self.rest.take() else {
            return false;
        };
        if self.state.mode != Mode::Normal {
            return false;
        }
        let changed = self
            .panes
            .get_mut(pane)
            .is_some_and(|p| p.pointed(x, y, true));
        self.grant_wishes(pane);
        changed
    }
}
