//! Completion while typing: when to ask for suggestions, which fit what is typed, and
//! putting one in. The app asks the servers and draws the list.

use hefest_core::model::assist::{Edit, More, Suggestion};
use hefest_core::{Key, KeyCode, Mods};
use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use ropey::Rope;

use crate::change::{Change, ChangeSet};
use crate::document::Document;
use crate::editor::Editor;
use crate::selection::Selection;
use crate::syntax::Hl;

/// Rows a page moves.
const PAGE: isize = 8;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where the word before `at` begins.
fn word_start(rope: &Rope, at: usize) -> usize {
    let mut before = rope.chars_at(at);
    let mut from = at;
    while before.prev().is_some_and(is_word) {
        from -= 1;
    }
    from
}

/// Whether `at` is right after a character of a comment or a string.
fn in_prose(doc: &Document, at: usize) -> bool {
    let rope = doc.text();
    let Some(syntax) = doc.syntax.as_ref().filter(|_| at > 0) else {
        return false;
    };
    let byte = rope.char_to_byte(at - 1);
    let spans = syntax.highlight(rope, byte..byte + 1);
    // What is inside another comes after it.
    let here = spans.iter().rfind(|s| s.start <= byte && byte < s.end);
    here.is_some_and(|s| matches!(s.hl, Hl::Comment | Hl::String))
}

/// Suggestions for the word at the cursor.
#[derive(Debug, Clone)]
pub struct Completion {
    all: Vec<Suggestion>,
    /// Those that fit, best first.
    shown: Vec<usize>,
    selected: usize,
    /// The person moved to the selected one.
    chosen: bool,
    by_hand: bool,
    incomplete: bool,
    /// Where the word begins, and what is typed of it.
    from: usize,
    typed: String,
}

/// A suggestion that was put in.
#[derive(Debug, Clone)]
pub struct Accepted {
    pub id: usize,
    /// Whether everything that belongs to it is in; else its server has to be asked, and
    /// `finish` puts in the rest.
    pub whole: bool,
    line: usize,
    /// The text above it, to see that nothing moved meanwhile.
    above: Rope,
}

impl Completion {
    pub fn shown(&self) -> impl ExactSizeIterator<Item = &Suggestion> {
        self.shown.iter().map(|i| &self.all[*i])
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn current(&self) -> Option<&Suggestion> {
        Some(&self.all[*self.shown.get(self.selected)?])
    }

    /// Where the word begins (a char).
    pub fn from(&self) -> usize {
        self.from
    }

    /// Which chars of `label` are the typed ones.
    pub fn marks(&self, label: &str) -> Vec<u32> {
        let mut marks = Vec::new();
        if let Some(atom) = atom(&self.typed) {
            let mut chars = Vec::new();
            let mut matcher = Matcher::new(Config::DEFAULT);
            atom.indices(Utf32Str::new(label, &mut chars), &mut matcher, &mut marks);
            marks.sort_unstable();
            marks.dedup();
        }
        marks
    }

    /// Learns more about one.
    pub fn learn(&mut self, id: usize, more: More) {
        if let Some(s) = self.all.iter_mut().find(|s| s.id == id) {
            s.more = more;
        }
    }

    fn go(&mut self, by: isize) {
        let last = self.shown.len().saturating_sub(1);
        // One step past an end goes to the other one.
        self.selected = match (by, self.selected) {
            (-1, 0) => last,
            (1, at) if at == last => 0,
            (by, at) => at.saturating_add_signed(by).min(last),
        };
        self.chosen = true;
    }

    pub fn select(&mut self, row: usize) {
        self.selected = row.min(self.shown.len().saturating_sub(1));
        self.chosen = true;
    }

    /// Fits the list to what is typed now. `false` when it has nothing to do here any more.
    fn follow(&mut self, doc: &Document, ed: &Editor) -> bool {
        let rope = doc.text();
        let head = ed.primary().head;
        if ed.selection.len() > 1 || !ed.primary().is_empty() || ed.prompt.is_some() {
            return false;
        }
        if head < self.from || head > rope.len_chars() {
            return false;
        }
        let typed = rope.slice(self.from..head);
        if !typed.chars().all(is_word) {
            return false;
        }
        let was = self.current().filter(|_| self.chosen).map(|s| s.id);
        self.typed = typed.to_string();
        let start = rope.line_to_char(rope.char_to_line(head));
        self.shown = rank(&self.all, &self.typed, |s| match s.from {
            // It replaces more than the word, such as `<app-` before `ro`.
            Some(from) if start + from < self.from => {
                Some(rope.slice(start + from..head).to_string())
            }
            _ => None,
        });
        let place = |id: usize| self.shown.iter().position(|i| self.all[*i].id == id);
        let kept = was.and_then(place);
        self.chosen = kept.is_some();
        self.selected = kept
            .or_else(|| {
                let likely = |i: &usize| self.typed.is_empty() && self.all[*i].likely;
                self.shown.iter().position(likely)
            })
            .unwrap_or(0);
        !self.shown.is_empty()
    }

    /// Whether enter means the suggestion, not a new line.
    fn enters(&self) -> bool {
        self.chosen || self.by_hand || !self.typed.is_empty()
    }

    /// Puts the selected one in. Nothing if that would change nothing.
    fn accept(&self, doc: &mut Document, ed: &mut Editor) -> Option<Accepted> {
        let s = self.current()?;
        let rope = doc.text();
        let head = ed.primary().head;
        let line = rope.char_to_line(head);
        let start = rope.line_to_char(line);
        let end = start + crate::graphemes::line_len_without_break(rope.line(line));
        let main = match &s.more.instead {
            Some((edit, _)) => Change {
                from: place(rope, edit.start).min(head),
                to: head,
                text: breaks(&edit.text, doc),
            },
            None => Change {
                from: s.from.map_or(self.from, |c| start + c).min(head),
                to: (head + s.past).min(end).max(head),
                text: breaks(&s.insert, doc),
            },
        };
        let accepted = Accepted {
            id: s.id,
            whole: s.more.known,
            line,
            above: rope.slice(..start).into(),
        };
        let same = rope.slice(main.from..main.to) == main.text.as_str();
        if same && s.more.known && s.more.edits.is_empty() {
            return None;
        }
        let cursor = s.more.instead.as_ref().and_then(|i| i.1);
        let edits = elsewhere(&s.more.edits, doc, line);
        put(doc, ed, main, edits, cursor);
        Some(accepted)
    }
}

/// What a server said late about a suggestion that is in already: its import, or for C#'s
/// `override` the whole method. `false` when the text has changed too much for that.
pub fn finish(done: &Accepted, more: &More, doc: &mut Document, ed: &mut Editor) -> bool {
    let rope = doc.text();
    let head = ed.primary().head;
    if done.line >= rope.len_lines() || rope.slice(..rope.line_to_char(done.line)) != done.above {
        return false;
    }
    if let Some((edit, cursor)) = &more.instead {
        let from = place(rope, edit.start);
        if edit.start.0 != done.line || from > head || rope.char_to_line(head) != done.line {
            return false;
        }
        let main = Change {
            from,
            to: head,
            text: breaks(&edit.text, doc),
        };
        let edits = elsewhere(&more.edits, doc, done.line);
        put(doc, ed, main, edits, *cursor);
        return true;
    }
    let edits = elsewhere(&more.edits, doc, done.line);
    if !edits.is_empty() {
        let cs = ChangeSet::new(edits);
        let (before, after) = (ed.selection.clone(), ed.selection.map(&cs));
        doc.apply(cs, before, after.clone(), false);
        ed.set_selection(doc, after);
    }
    true
}

/// The char at a line and column, or the nearest there is.
fn place(rope: &Rope, (line, col): (usize, usize)) -> usize {
    if line >= rope.len_lines() {
        return rope.len_chars();
    }
    let len = crate::graphemes::line_len_without_break(rope.line(line));
    rope.line_to_char(line) + col.min(len)
}

/// `text` with the document's line breaks.
fn breaks(text: &str, doc: &Document) -> String {
    let text = text.replace("\r\n", "\n");
    text.replace('\n', doc.line_ending.as_str())
}

/// The changes that go with a suggestion, away from its own line.
fn elsewhere(edits: &[Edit], doc: &Document, line: usize) -> Vec<Change> {
    let rope = doc.text();
    let mut all: Vec<Change> = edits
        .iter()
        .filter(|e| e.end.0 < line || e.end == (line, 0) || e.start.0 > line)
        .map(|e| Change {
            from: place(rope, e.start),
            to: place(rope, e.end).max(place(rope, e.start)),
            text: breaks(&e.text, doc),
        })
        .collect();
    all.sort_by_key(|c| (c.from, c.to));
    let overlap = all.windows(2).any(|w| w[1].from < w[0].to);
    if overlap { Vec::new() } else { all }
}

/// One step to undo: the text at the cursor and what goes with it.
fn put(
    doc: &mut Document,
    ed: &mut Editor,
    main: Change,
    mut edits: Vec<Change>,
    cursor: Option<usize>,
) {
    let (from, len) = (main.from, main.text.chars().count());
    // An import may be put right where the line begins.
    edits.retain(|e| e.to <= main.from || e.from >= main.to);
    let moved: isize = edits
        .iter()
        .filter(|e| e.to <= main.from)
        .map(|e| e.text.chars().count() as isize - (e.to - e.from) as isize)
        .sum();
    edits.push(main);
    let start = from.saturating_add_signed(moved);
    let at = start + len;
    let before = ed.selection.clone();
    doc.apply(ChangeSet::new(edits), before, Selection::point(at), false);
    // The server counts the cursor's place without the changes elsewhere.
    let wanted = cursor
        .filter(|c| moved == 0 && *c <= doc.text().len_utf16_cu())
        .map(|c| doc.text().utf16_cu_to_char(c));
    let at = wanted.filter(|w| (start..=at).contains(w)).unwrap_or(at);
    ed.set_selection(doc, Selection::point(at));
    ed.typing_streak = None;
}

fn atom(typed: &str) -> Option<Atom> {
    (!typed.is_empty()).then(|| {
        Atom::new(
            typed,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
            false,
        )
    })
}

/// The suggestions that fit `typed` (or what `other` says for one), best first: those that
/// begin with it, in the server's order, then those with its letters inside.
fn rank(
    all: &[Suggestion],
    typed: &str,
    other: impl Fn(&Suggestion) -> Option<String>,
) -> Vec<usize> {
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut chars = Vec::new();
    let usual = (atom(typed), typed.to_lowercase());
    let mut fits: Vec<(u8, u16, usize)> = Vec::new();
    for (i, s) in all.iter().enumerate() {
        let own = other(s);
        let whole = own.as_deref().unwrap_or(typed);
        let own = own.as_deref().map(|t| (atom(t), t.to_lowercase()));
        let (atom, lower) = own.as_ref().unwrap_or(&usual);
        let Some(atom) = atom else {
            fits.push((0, 0, i));
            continue;
        };
        let text = Utf32Str::new(&s.filter, &mut chars);
        let Some(score) = atom.score(text, &mut matcher) else {
            continue;
        };
        let (group, score) = if s.filter.starts_with(whole) {
            (0, 0)
        } else if s.filter.to_lowercase().starts_with(lower.as_str()) {
            (1, 0)
        } else {
            (2, u16::MAX - score)
        };
        fits.push((group, score, i));
    }
    fits.sort_by(|a, b| {
        let key = |f: &(u8, u16, usize)| (f.0, f.1);
        let (x, y) = (&all[a.2], &all[b.2]);
        let old = x.deprecated.cmp(&y.deprecated);
        key(a)
            .cmp(&key(b))
            .then(old)
            .then_with(|| x.sort.cmp(&y.sort))
            .then_with(|| x.label.cmp(&y.label))
    });
    // Two servers may know the same name.
    let mut seen = std::collections::HashSet::new();
    fits.retain(|f| seen.insert((&all[f.2].label, &all[f.2].insert, &all[f.2].detail)));
    fits.into_iter().map(|f| f.2).collect()
}

/// A question for the servers: what could be typed here?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    /// Answers carry it: only those to the last question count.
    pub number: u64,
    /// The cursor: line and char column.
    pub at: (usize, usize),
    /// One of the servers' signs, just typed.
    pub sign: Option<char>,
}

/// What a key did to the list.
#[derive(Debug, Clone)]
pub enum Press {
    /// It is the editor's.
    Pass,
    /// It moved in the list or closed it.
    Took,
    Accepted(Accepted),
}

/// The list of an editor, and when it opens.
#[derive(Debug, Clone, Default)]
pub struct Typing {
    pub list: Option<Completion>,
    /// Ask while typing, not only by hand.
    pub auto: bool,
    /// The signs after which the file's servers have something to suggest.
    pub signs: String,
    number: u64,
    /// The last question answered.
    answered: u64,
    /// The question that is under way: its word, where the cursor was, and who asked.
    asked: Option<(usize, usize, bool)>,
    /// The word whose list was put away.
    closed: Option<usize>,
}

impl Typing {
    pub fn close(&mut self) {
        self.list = None;
        self.asked = None;
        // No answer counts any more.
        self.number += 1;
    }

    fn ask(&mut self, doc: &Document, ed: &Editor, sign: Option<char>, by_hand: bool) -> Ask {
        let head = ed.primary().head;
        self.number += 1;
        self.asked = Some((word_start(doc.text(), head), head, by_hand));
        Ask {
            number: self.number,
            at: ed.cursor_line_col(doc),
            sign,
        }
    }

    /// The person wants the list.
    pub fn open(&mut self, doc: &Document, ed: &Editor) -> Option<Ask> {
        if ed.prompt.is_some() || ed.selection.len() > 1 || !ed.primary().is_empty() {
            return None;
        }
        self.closed = None;
        self.list = None;
        Some(self.ask(doc, ed, None, true))
    }

    /// A key, before the editor gets it.
    pub fn press(&mut self, key: Key, doc: &mut Document, ed: &mut Editor) -> Press {
        let Some(list) = &mut self.list else {
            return Press::Pass;
        };
        let by = match key.code {
            _ if key.mods == Mods::CTRL => match key.code {
                KeyCode::Char('n') => 1,
                KeyCode::Char('p') => -1,
                _ => return Press::Pass,
            },
            _ if key.mods != Mods::NONE => return Press::Pass,
            KeyCode::Down => 1,
            KeyCode::Up => -1,
            KeyCode::PageDown => PAGE,
            KeyCode::PageUp => -PAGE,
            KeyCode::Esc => {
                self.closed = Some(list.from);
                self.close();
                // In vim it also ends insert mode, as always.
                return if ed.vim.is_some() {
                    Press::Pass
                } else {
                    Press::Took
                };
            }
            KeyCode::Tab => 0,
            KeyCode::Enter if list.enters() => 0,
            _ => return Press::Pass,
        };
        if by != 0 {
            list.go(by);
            return Press::Took;
        }
        self.accept(doc, ed)
    }

    /// Puts the selected suggestion in.
    pub fn accept(&mut self, doc: &mut Document, ed: &mut Editor) -> Press {
        let done = self.list.as_ref().and_then(|l| l.accept(doc, ed));
        self.close();
        done.map_or(Press::Pass, Press::Accepted)
    }

    /// After a key (`typed`: it put this character into the text), or anything else that may
    /// have changed the text or moved the cursor.
    pub fn after(&mut self, typed: Option<char>, doc: &Document, ed: &Editor) -> Option<Ask> {
        let head = ed.primary().head;
        let open = self
            .list
            .as_mut()
            .map(|l| (l.follow(doc, ed), l.incomplete));
        match open {
            // Without a letter left, a list that came by itself goes by itself.
            Some((true, incomplete)) => {
                let list = self.list.as_ref()?;
                if typed.is_none() && list.typed.is_empty() && !list.by_hand {
                    self.close();
                    return None;
                }
                let by_hand = list.by_hand;
                let again = incomplete && typed.is_some() && self.asked.is_none();
                return again.then(|| self.ask(doc, ed, None, by_hand));
            }
            Some((false, _)) => self.close(),
            None => {}
        }
        let Some(c) = typed.filter(|_| self.auto && ed.prompt.is_none()) else {
            // The answer to come may still fit, unless the cursor left the word.
            let from = word_start(doc.text(), head);
            if self.asked.is_some_and(|a| a.0 != from) {
                self.close();
            }
            return None;
        };
        if ed.selection.len() > 1 || !ed.primary().is_empty() {
            return None;
        }
        if !c.is_whitespace() && !is_word(c) {
            self.closed = None;
            let known = self.signs.contains(c);
            return known.then(|| self.ask(doc, ed, Some(c), false));
        }
        if !is_word(c) {
            return None;
        }
        let from = word_start(doc.text(), head);
        let busy = self.asked.is_some_and(|a| a.0 == from);
        let number = doc.text().get_char(from).is_some_and(|c| c.is_numeric());
        if busy || number || self.closed == Some(from) || in_prose(doc, head) {
            return None;
        }
        Some(self.ask(doc, ed, None, false))
    }

    /// Whether an answer to question `number` still counts. Ones that do not come late, and
    /// must not take the place of what is on the list.
    pub fn waits_for(&self, number: u64) -> bool {
        number == self.number
    }

    /// Answers to question `number`, from one of the servers. May lead to another question,
    /// when more was typed meanwhile.
    pub fn offer(
        &mut self,
        number: u64,
        items: Vec<Suggestion>,
        incomplete: bool,
        doc: &Document,
        ed: &Editor,
    ) -> Option<Ask> {
        if !self.waits_for(number) {
            return None;
        }
        let first = self.answered != number;
        self.answered = number;
        let (from, was, by_hand) = match (self.asked.take(), &self.list) {
            (Some(asked), _) => asked,
            (None, Some(l)) => (l.from, ed.primary().head, l.by_hand),
            // An earlier server had nothing.
            (None, None) => {
                let head = ed.primary().head;
                (word_start(doc.text(), head), head, false)
            }
        };
        let empty = items.is_empty();
        match self.list.as_mut().filter(|l| l.from == from) {
            Some(list) if first => {
                let was = list.current().filter(|_| list.chosen).cloned();
                list.all = items;
                list.incomplete = incomplete;
                // Its number is another one now.
                let same = |s: &&Suggestion| was.as_ref().is_some_and(|w| w.label == s.label);
                let now = list.all.iter().position(|s| same(&s));
                list.chosen = now.is_some();
                list.shown = now.into_iter().collect();
                list.selected = 0;
            }
            Some(list) => {
                list.all.extend(items);
                list.incomplete |= incomplete;
            }
            None => {
                self.list = Some(Completion {
                    all: items,
                    shown: Vec::new(),
                    selected: 0,
                    chosen: false,
                    by_hand,
                    incomplete,
                    from,
                    typed: String::new(),
                });
            }
        }
        let head = ed.primary().head;
        let fits = self.list.as_mut().is_some_and(|l| l.follow(doc, ed));
        if !fits {
            self.list = None;
        }
        // The answer is about less than what is typed now.
        let behind = head != was && word_start(doc.text(), head) == from;
        (behind && (incomplete || empty)).then(|| self.ask(doc, ed, None, by_hand))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::document::DocId;
    use crate::editor::MemoryClipboard;

    struct Desk {
        doc: Document,
        ed: Editor,
        t: Typing,
    }

    impl Desk {
        /// The cursor is at the `|`.
        fn new(text: &str) -> Self {
            let at = text.chars().position(|c| c == '|').unwrap();
            let text = text.replace('|', "");
            let path = Some("a.rs".into());
            let doc = Document::from_bytes(DocId(1), path, text.as_bytes()).unwrap();
            let mut ed = Editor::new(false);
            ed.auto_close = false;
            ed.sync(&doc);
            ed.set_selection(&doc, Selection::point(at));
            let t = Typing {
                auto: true,
                signs: ".".into(),
                ..Typing::default()
            };
            Self { doc, ed, t }
        }

        fn key(&mut self, key: Key) -> Option<Ask> {
            match self.t.press(key, &mut self.doc, &mut self.ed) {
                Press::Pass => {}
                _ => return None,
            }
            let version = self.doc.version();
            let mut clipboard = MemoryClipboard::default();
            self.ed.handle_key(&mut self.doc, key, &mut clipboard);
            let typed = match key.code {
                KeyCode::Char(c) if self.doc.version() != version => Some(c),
                _ => None,
            };
            self.t.after(typed, &self.doc, &self.ed)
        }

        fn typed(&mut self, text: &str) -> Vec<Ask> {
            text.chars()
                .filter_map(|c| self.key(Key::char(c)))
                .collect()
        }

        fn offer(&mut self, ask: Ask, labels: &[&str], incomplete: bool) -> Option<Ask> {
            let items = labels.iter().enumerate();
            let items = items.map(|(i, l)| plain(i, l)).collect();
            self.t
                .offer(ask.number, items, incomplete, &self.doc, &self.ed)
        }

        fn labels(&self) -> Vec<&str> {
            let list = self.t.list.as_ref();
            list.map_or(vec![], |l| l.shown().map(|s| s.label.as_str()).collect())
        }

        fn text(&self) -> String {
            let mut text = self.doc.text().to_string();
            let at = self.doc.text().char_to_byte(self.ed.primary().head);
            text.insert(at, '|');
            text
        }
    }

    fn plain(id: usize, label: &str) -> Suggestion {
        Suggestion {
            id,
            label: label.into(),
            filter: label.into(),
            sort: label.into(),
            insert: label.into(),
            more: More {
                known: true,
                ..More::default()
            },
            ..Suggestion::default()
        }
    }

    #[test]
    fn a_list_opens_narrows_and_is_put_in() {
        let mut d = Desk::new("let x = |;\n");
        let asks = d.typed("pr");
        assert_eq!(asks.len(), 1, "one question for one word");
        assert_eq!((asks[0].at, asks[0].sign), ((0, 9), None));
        // Those that begin with it come first, in the server's order.
        assert!(
            d.offer(asks[0], &["Pr", "apropos", "print", "prefix", "map"], false)
                .is_none()
        );
        assert_eq!(d.labels(), ["prefix", "print", "Pr", "apropos"]);
        assert_eq!(d.t.list.as_ref().unwrap().marks("apropos"), [1, 2]);
        assert!(d.typed("i").is_empty());
        assert_eq!(d.labels(), ["print", "prefix"]);
        d.key(Key::plain(KeyCode::Enter));
        assert_eq!(d.text(), "let x = print|;\n");
        assert!(d.t.list.is_none());
        // One step to undo.
        d.ed.undo(&mut d.doc);
        assert_eq!(d.text(), "let x = pri|;\n");
    }

    #[test]
    fn signs_ask_and_enter_stays_a_new_line() {
        let mut d = Desk::new("a|\n");
        let asks = d.typed(".");
        assert_eq!(asks[0].sign, Some('.'));
        d.offer(asks[0], &["len", "map"], false);
        assert_eq!(d.labels(), ["len", "map"]);
        // Nothing typed, nothing chosen.
        d.key(Key::plain(KeyCode::Enter));
        assert_eq!(d.text(), "a.\n|\n");

        let mut d = Desk::new("a|\n");
        let ask = d.typed(".")[0];
        d.offer(ask, &["len", "map"], false);
        d.key(Key::plain(KeyCode::Down));
        d.key(Key::plain(KeyCode::Enter));
        assert_eq!(d.text(), "a.map|\n");
        // Going on after the word leaves no list, and typing it again asks again.
        assert!(d.typed("(").is_empty());
        assert_eq!(d.typed("b").len(), 1);
    }

    #[test]
    fn esc_puts_it_away_for_this_word() {
        let mut d = Desk::new("|\n");
        let ask = d.typed("a")[0];
        d.offer(ask, &["abc"], false);
        d.key(Key::plain(KeyCode::Esc));
        assert!(d.t.list.is_none() && d.typed("b").is_empty());
        assert_eq!(d.typed(" c").len(), 1);
        // By hand it comes back.
        assert!(d.t.open(&d.doc, &d.ed).is_some());
    }

    #[test]
    fn numbers_and_comments_are_left_alone() {
        let mut d = Desk::new("let a = |; // \n");
        assert!(d.typed("12u").is_empty());
        let mut d = Desk::new("// |\n");
        let path = std::path::Path::new("a.rs");
        let (_, tree) =
            crate::syntax::parse_now(crate::Lang::detect(path).unwrap(), d.doc.text()).unwrap();
        let version = d.doc.version();
        d.doc.install_tree(version, tree, Vec::new());
        assert!(d.typed("word").is_empty());
    }

    #[test]
    fn a_late_or_partial_answer_leads_to_another_question() {
        let mut d = Desk::new("|\n");
        let ask = d.typed("p")[0];
        assert!(d.typed("ri").is_empty(), "the question is under way");
        // Only some of what begins with `p`: ask about `pri`.
        let again = d.offer(ask, &["pa", "print"], true).unwrap();
        assert_eq!((d.labels(), again.at), (vec!["print"], (0, 3)));
        assert!(d.offer(ask, &["old"], false).is_none());
        d.offer(again, &["print", "println"], false);
        assert_eq!(d.labels(), ["print", "println"]);
        // A second server adds its own.
        d.offer(again, &["prime"], false);
        assert_eq!(d.labels(), ["prime", "print", "println"]);
        // The cursor went elsewhere before the answer came.
        let mut d = Desk::new("|\nabc\n");
        let ask = d.typed("p")[0];
        d.key(Key::plain(KeyCode::Down));
        d.offer(ask, &["print"], false);
        assert!(d.labels().is_empty());
    }

    #[test]
    fn imports_come_along_now_or_later() {
        let import = |text: &str| More {
            known: true,
            edits: vec![Edit {
                start: (0, 0),
                end: (0, 0),
                text: text.into(),
            }],
            ..More::default()
        };
        let mut d = Desk::new("fn a() {}\n|\n");
        let ask = d.typed("Ha")[0];
        let mut s = plain(3, "HashMap");
        s.more = import("use x;\n");
        d.t.offer(ask.number, vec![s], false, &d.doc, &d.ed);
        d.key(Key::plain(KeyCode::Tab));
        assert_eq!(d.text(), "use x;\nfn a() {}\nHashMap|\n");

        // The server says so only when asked; the person has typed on.
        let mut d = Desk::new("fn a() {}\n|\n");
        let ask = d.typed("Ha")[0];
        let mut s = plain(3, "HashMap");
        s.more = More::default();
        d.t.offer(ask.number, vec![s], false, &d.doc, &d.ed);
        let tab = Key::plain(KeyCode::Tab);
        let Press::Accepted(done) = d.t.press(tab, &mut d.doc, &mut d.ed) else {
            panic!("not put in");
        };
        assert!(!done.whole && done.id == 3);
        d.typed(";");
        assert!(finish(&done, &import("use x;\n"), &mut d.doc, &mut d.ed));
        assert_eq!(d.text(), "use x;\nfn a() {}\nHashMap;|\n");
        // The text above has changed: hands off.
        assert!(!finish(&done, &import("use x;\n"), &mut d.doc, &mut d.ed));
    }

    #[test]
    fn an_override_becomes_the_whole_method() {
        let more = More {
            known: true,
            instead: Some((
                Edit {
                    start: (1, 4),
                    end: (1, 14),
                    text: "public override string ToString()\n    {\n        X;\n    }".into(),
                },
                Some(56),
            )),
            ..More::default()
        };
        let start = |more: More| {
            let mut d = Desk::new("{\n    override |\n}\n");
            let ask = d.typed("T")[0];
            let mut s = plain(1, "ToString()");
            (s.filter, s.insert, s.more) = ("ToString".into(), "T".into(), more);
            d.t.offer(ask.number, vec![s], false, &d.doc, &d.ed);
            d
        };
        let whole = "{\n    public override string ToString()\n    {\n        X;|\n    }\n}\n";
        let mut d = start(more.clone());
        d.key(Key::plain(KeyCode::Enter));
        assert_eq!(d.text(), whole);
        // Before its server has said it.
        let mut d = start(More::default());
        let enter = Key::plain(KeyCode::Enter);
        let Press::Accepted(done) = d.t.press(enter, &mut d.doc, &mut d.ed) else {
            panic!("not put in");
        };
        assert!(finish(&done, &more, &mut d.doc, &mut d.ed));
        assert_eq!(d.text(), whole);
    }

    #[test]
    fn a_suggestion_may_replace_more_than_the_word() {
        let mut d = Desk::new("<app-|x>\n");
        let ask = d.typed("r")[0];
        let mut s = plain(1, "app-root");
        (s.from, s.past) = (Some(1), 1);
        d.t.offer(ask.number, vec![s, plain(2, "row")], false, &d.doc, &d.ed);
        d.typed("o");
        assert_eq!(d.labels(), ["app-root", "row"]);
        d.key(Key::plain(KeyCode::Enter));
        assert_eq!(d.text(), "<app-root|>\n");
    }
}
