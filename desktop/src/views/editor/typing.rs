//! Typing through the system: dead keys, emoji, and languages that are composed.

use super::*;

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let rope = self.rope();
        let end = rope.len_utf16_cu();
        let r = range.start.min(end)..range.end.min(end);
        let chars = rope.utf16_cu_to_char(r.start)..rope.utf16_cu_to_char(r.end);
        *actual = Some(r);
        Some(rope.slice(chars).to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (rope, p) = (self.rope(), self.ed.primary());
        let at = |c: usize| rope.char_to_utf16_cu(c.min(rope.len_chars()));
        Some(UTF16Selection {
            range: at(p.from())..at(p.to()),
            reversed: p.head < p.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let (rope, r) = (self.rope(), self.composing.as_ref()?);
        let at = |c: usize| rope.char_to_utf16_cu(c.min(rope.len_chars()));
        Some(at(r.start)..at(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.composing = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_composed(range);
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            // One letter goes the usual way: it may close a bracket, or end an indent.
            (Some(c), None) => {
                self.press(Key::new(KeyCode::Char(c), Mods::NONE), cx);
            }
            (Some(_), Some(_)) => {
                self.ed.handle_paste(&mut self.file.borrow_mut(), text);
                self.touched(cx);
            }
            _ => self.touched(cx),
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The find field takes only finished text.
        if self.ed.prompt.is_some() {
            return;
        }
        self.drop_composed(range);
        if !text.is_empty() {
            let from = self.ed.primary().from();
            self.ed.insert_text(&mut self.file.borrow_mut(), text);
            self.composing = Some(from..from + text.chars().count());
        }
        self.touched(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let rope = self.rope();
        self.box_of(rope.utf16_cu_to_char(range.start.min(rope.len_utf16_cu())))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.char_at(p);
        Some(self.doc().text().char_to_utf16_cu(at))
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.types()
    }
}
