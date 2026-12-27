//! What the language servers are asked while you type, and what comes of it. What is shown of it
//! is in `views::assist`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Context, Entity};
use hefest_core::model::assist::More;
use hefest_editor::complete::{Accepted, Ask};
use hefest_lsp::position::unit_col;
use hefest_lsp::{Answer, Pos, suggest};

use crate::code::lsp::{Asked, Of};
use crate::views::editor::EditorView;
use crate::workspace::Workspace;

// ---- the questions ---------------------------------------------------------------------

/// How long a server has. Its first answer may take a while: it reads the project then.
const TIME: Duration = Duration::from_secs(10);

impl Workspace {
    /// Where a server is asked about: a line of the text and a char column in it.
    pub fn spot(text: &str, (line, col): (usize, usize), client: &hefest_lsp::Client) -> Pos {
        Pos {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            character: unit_col(text, col, client.encoding()),
        }
    }

    /// Lets an editor know what its file's servers can do.
    pub fn tune_typing(&mut self, editor: &Entity<EditorView>, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).path().cloned() else {
            return;
        };
        let able = self.lsp.of(&path).filter(|(_, c)| c.can_complete());
        let signs: String = able.map(|(_, c)| c.triggers()).collect();
        let auto = self.config.editor.suggest;
        editor.update(cx, |e, _| {
            let typing = &mut e.assist.typing;
            typing.auto = auto;
            if typing.signs != signs {
                typing.signs = signs;
            }
        });
    }

    pub fn ask_suggestions(
        &mut self,
        editor: &Entity<EditorView>,
        ask: Ask,
        cx: &mut Context<Self>,
    ) {
        self.sync_lsp(cx);
        let (path, line) = {
            let e = editor.read(cx);
            let line = e.doc().text().get_line(ask.at.0).map(|l| l.to_string());
            (e.path().cloned(), line)
        };
        let (Some(path), Some(line)) = (path, line) else {
            return;
        };
        let suits = |c: &hefest_lsp::Client| {
            c.can_complete() && ask.sign.is_none_or(|s| c.triggers().contains(s))
        };
        let able = self.lsp.of(&path).filter(|(_, c)| suits(c));
        let ids: Vec<String> = able.map(|(id, _)| id.clone()).collect();
        if ids.is_empty() {
            editor.update(cx, |e, cx| e.offer(ask.number, Vec::new(), false, cx));
            return;
        }
        for id in ids {
            let asked = Asked::Suggestions {
                editor: editor.clone(),
                server: id.clone(),
                ask,
                line: line.clone(),
            };
            let token = self.asking(asked, TIME, cx);
            if let Some((_, client)) = self.lsp.servers.get(&id) {
                client.complete(token, &path, Self::spot(&line, ask.at, client), ask.sign);
            }
        }
    }

    pub fn on_suggestions(
        &mut self,
        editor: &Entity<EditorView>,
        server: String,
        ask: Ask,
        line: &str,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        if !editor.read(cx).assist.typing.waits_for(ask.number) {
            return;
        }
        let (encoding, incomplete, raw) = match answer {
            Answer::Suggestions(encoding, incomplete, raw) => (encoding, incomplete, raw),
            _ => (Default::default(), false, Vec::new()),
        };
        let tells = self
            .lsp
            .servers
            .get(&server)
            .is_some_and(|s| s.1.can_tell());
        let of = Some((editor.entity_id(), ask.number));
        if self.lsp.offered.of != of {
            self.lsp.offered.of = of;
            self.lsp.offered.items.clear();
        }
        let first = self.lsp.offered.items.len();
        let text = editor.read(cx).doc().text().clone();
        let lines = |n: usize| text.get_line(n).map_or(String::new(), |l| l.to_string());
        let items = raw.iter().enumerate();
        let items = items
            .map(|(i, r)| r.suggestion(first + i, encoding, (line, ask.at.1), tells, &lines))
            .collect();
        let known = raw.into_iter().map(|r| (server.clone(), r.item));
        self.lsp.offered.items.extend(known);
        editor.update(cx, |e, cx| e.offer(ask.number, items, incomplete, cx));
    }

    /// Asks the server of suggestion `id` for all there is to say about it; `done` when it is
    /// in the text already.
    pub fn ask_more(
        &mut self,
        editor: &Entity<EditorView>,
        id: usize,
        done: Option<Accepted>,
        cx: &mut Context<Self>,
    ) {
        // One at a time: whoever holds an arrow key passes many.
        if done.is_none() && self.lsp.offered.telling {
            return;
        }
        let Some(of) = self.lsp.offered.of.filter(|o| o.0 == editor.entity_id()) else {
            return;
        };
        let Some((server, item)) = self.lsp.offered.items.get(id).cloned() else {
            return;
        };
        self.lsp.offered.telling |= done.is_none();
        let editor = editor.clone();
        let asked = Asked::More {
            editor,
            of,
            id,
            done,
        };
        let token = self.asking(asked, TIME, cx);
        if let Some((_, client)) = self.lsp.servers.get(&server) {
            client.tell(token, &item);
        }
    }

    pub fn on_more(
        &mut self,
        editor: &Entity<EditorView>,
        of: Of,
        id: usize,
        done: Option<Accepted>,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        let text = editor.read(cx).doc().text().clone();
        let lines = |n: usize| text.get_line(n).map_or(String::new(), |l| l.to_string());
        let more = match answer {
            Answer::More(encoding, item) => suggest::more_of(&item, encoding, "", &lines),
            // Not asked again.
            _ => More {
                known: true,
                ..More::default()
            },
        };
        if let Some(done) = done {
            editor.update(cx, |e, cx| e.finish(&done, &more, cx));
            return;
        }
        self.lsp.offered.telling = false;
        let same = self.lsp.offered.of == Some(of);
        editor.update(cx, |e, cx| {
            if let Some(list) = e.assist.typing.list.as_mut().filter(|_| same) {
                list.learn(id, more);
            }
            // The selection may be elsewhere by now.
            e.look(cx);
        });
    }

    /// Asks what the name at a char is.
    pub fn ask_info(
        &mut self,
        editor: &Entity<EditorView>,
        at: usize,
        by_key: bool,
        cx: &mut Context<Self>,
    ) {
        self.sync_lsp(cx);
        let (path, line, col, text) = {
            let e = editor.read(cx);
            let doc = e.doc();
            let line = doc.text().char_to_line(at.min(doc.text().len_chars()));
            let col = at - doc.text().line_to_char(line);
            let Some(path) = e.path().cloned() else {
                return;
            };
            (path, line, col, doc.text().line(line).to_string())
        };
        let able = self.lsp.of(&path).filter(|(_, c)| c.can_hover());
        let ids: Vec<String> = able.map(|(id, _)| id.clone()).collect();
        if ids.is_empty() && by_key {
            self.say(
                "No language server here says what a name is, or it is still starting".into(),
                cx,
            );
        }
        let left = Rc::new(Cell::new(ids.len()));
        for id in ids {
            let asked = Asked::Info {
                editor: editor.clone(),
                at,
                by_key,
                left: left.clone(),
            };
            let token = self.asking(asked, TIME, cx);
            if let Some((_, client)) = self.lsp.servers.get(&id) {
                client.hover(token, &path, Self::spot(&text, (line, col), client));
            }
        }
    }

    pub fn on_info(
        &mut self,
        editor: &Entity<EditorView>,
        at: usize,
        by_key: bool,
        left: &Cell<usize>,
        answer: Answer,
        cx: &mut Context<Self>,
    ) {
        left.set(left.get().saturating_sub(1));
        let said = match answer {
            Answer::Hover(said) => said,
            _ => Vec::new(),
        };
        editor.update(cx, |e, cx| e.tell(at, by_key, said, cx));
        if by_key && left.get() == 0 && editor.read(cx).assist.info.is_none() {
            self.say("Nothing is known about this name".into(), cx);
        }
    }
}
