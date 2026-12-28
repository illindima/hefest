//! Where things are in a diff: scrolling, folding, choosing lines, stepping through the changes.

use super::*;
use hefest_editor::review;

impl DiffView {
    /// The first row that is seen, wholly or in part.
    pub fn top(&self) -> usize {
        let y = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
        (y / self.theme.size.code_row).max(0.) as usize
    }

    /// How many rows fit.
    pub fn fits(&self) -> usize {
        let height = self.scroll.0.borrow().base_handle.bounds().size.height;
        (f32::from(height) / self.theme.size.code_row) as usize
    }

    /// How far below the top edge a row is.
    pub fn screen_of(&self, row: usize) -> f32 {
        let y = f32::from(self.scroll.0.borrow().base_handle.offset().y);
        row as f32 * self.theme.size.code_row + y
    }

    /// Scrolls so that a row is `screen` below the top edge, or as near as there is room.
    pub fn scroll_to(&self, row: usize, screen: f32) {
        let mut state = self.scroll.0.borrow_mut();
        state.deferred_scroll_to_item = None;
        let y = (screen - row as f32 * self.theme.size.code_row).min(0.);
        state.base_handle.set_offset(point(px(0.), px(y)));
    }

    pub fn spot(&self, row: usize) -> Option<Spot> {
        match *self.rows.get(row)? {
            Row::File(f) => Some(Spot::File(f)),
            Row::Code(f, ReviewRow::Hunk(h)) => Some(Spot::Hunk(f, h)),
            Row::Code(f, ReviewRow::Fold(n)) => {
                Some(Spot::Line(f, self.files[f].review.first_hidden(n)))
            }
            Row::Code(f, row) => Some(Spot::Line(f, row.line()?)),
            _ => None,
        }
    }

    pub fn row_of(&self, spot: Spot) -> Option<usize> {
        let is = |row: Row| self.rows.iter().position(|r| *r == row);
        match spot {
            Spot::File(f) => is(Row::File(f)),
            Spot::Hunk(f, h) => is(Row::Code(f, ReviewRow::Hunk(h))),
            Spot::Line(f, line) => {
                let of = |r: &Row| match *r {
                    Row::Code(g, row) if g == f => Some(row),
                    _ => None,
                };
                let first = self.rows.iter().position(|r| of(r).is_some())?;
                let rows: Vec<_> = self.rows[first..].iter().map_while(of).collect();
                Some(first + self.files.get(f)?.review.row_of(&rows, line)?)
            }
        }
    }

    /// Lays the rows out again after `change`. What is selected, or else in sight, stays
    /// where it is.
    pub fn rearrange(&mut self, change: impl FnOnce(&mut Self)) {
        let seen = self.top()..self.top() + self.fits().max(1);
        let picked = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        let is_code = |r: &usize| {
            let row = self.rows.get(*r);
            matches!(row, Some(Row::Code(_, row)) if row.line().is_some())
        };
        let at = picked.or_else(|| seen.clone().find(is_code));
        let held = at.and_then(|r| Some((self.spot(r)?, self.screen_of(r))));
        change(self);
        self.picked = None;
        self.lay_out();
        if let Some((spot, screen)) = held
            && let Some(row) = self.row_of(spot)
        {
            self.scroll_to(row, screen);
            self.picked = picked.map(|_| (row, row));
        }
    }

    /// Shows hidden lines. They appear where the fold was.
    pub fn unfold(&mut self, f: usize, fold: usize, what: Show, cx: &mut Context<Self>) {
        self.files[f].review.show(fold, what);
        self.picked = None;
        self.lay_out();
        cx.notify();
    }

    pub fn lay_out(&mut self) {
        let message = if self.about.is_some() {
            0
        } else {
            self.message.len()
        };
        let mut rows: Vec<Row> = (0..message).map(Row::Message).collect();
        let mut said = Vec::new();
        let commit = self.many();
        for (f, file) in self.files.iter().enumerate() {
            if !self.wants(file) {
                continue;
            }
            if commit {
                rows.push(Row::File(f));
            }
            if !file.review.is_empty() {
                // A new file has nothing beside it: it gets all the room, unless asked for.
                let alone = self.style.view == DiffLayout::Auto && file.review.is_one_sided();
                let code = file.review.rows(self.split && !alone).into_iter();
                for row in code {
                    rows.push(Row::Code(f, row));
                    self.remarks_below(file, row, &mut said, &mut rows);
                }
            }
        }
        self.said = said;
        self.texts.clear();
        let mut n = 0;
        for s in &self.segments {
            match s {
                Segment::Text(t) => {
                    for l in t.lines() {
                        rows.push(Row::Text(self.texts.len()));
                        self.texts.push(l.to_string());
                    }
                }
                Segment::Conflict(c) => {
                    rows.push(Row::Choose(n));
                    let base = c.base.as_deref().unwrap_or("");
                    for (side, text) in [(0, c.ours.as_str()), (1, base), (2, &c.theirs)] {
                        for l in text.lines() {
                            rows.push(Row::Part(n, side, self.texts.len()));
                            self.texts.push(l.to_string());
                        }
                    }
                    n += 1;
                }
            }
        }
        self.rows = rows;
        let lines = || self.files.iter().flat_map(|f| &f.review.lines);
        let number = lines().filter_map(|l| l.new.max(l.old)).max().unwrap_or(1);
        self.numbers = (number.to_string().len().max(3) as f32 + 1.6) * self.char();
        let texts = lines().map(|l| &l.text).chain(&self.texts);
        let longest = texts.map(|t| hefest_editor::graphemes::widest([t.as_str()].into_iter(), 4));
        self.longest = longest.max().unwrap_or(0).min(LONG) as f32 * self.char();
        self.scroll_across(self.left);
        self.mark_changes();
    }

    fn remarks_below(
        &self,
        file: &ReviewFile,
        row: ReviewRow,
        said: &mut Vec<String>,
        rows: &mut Vec<Row>,
    ) {
        let Some(about) = &self.about else { return };
        let line = match row {
            ReviewRow::Pair(_, Some(i)) | ReviewRow::Line(i) => file.review.lines[i].new,
            _ => None,
        };
        let here = |r: &&Remark| r.path == file.path && Some(r.line as u32) == line;
        for remark in about.remarks.iter().filter(here) {
            let mut parts = vec![String::new()];
            for word in remark.text.split_whitespace() {
                let long = |p: &String| p.chars().count() + word.chars().count() >= REMARK;
                if parts.last().is_some_and(|p| !p.is_empty() && long(p)) {
                    parts.push(String::new());
                }
                if let Some(part) = parts.last_mut() {
                    part.push_str(if part.is_empty() { "" } else { " " });
                    part.push_str(word);
                }
            }
            for (i, part) in parts.into_iter().enumerate() {
                rows.push(Row::Remark(said.len(), i == 0));
                said.push(part);
            }
        }
    }

    /// Where the changes are, for the strip on the right.
    fn mark_changes(&mut self) {
        let (t, all) = (self.theme, self.rows.len().max(1) as f32);
        let mut marks: Vec<(Range<usize>, Hsla)> = Vec::new();
        for (at, row) in self.rows.iter().enumerate() {
            let color = match *row {
                Row::Code(_, ReviewRow::Pair(Some(l), Some(r))) if l != r => t.modified,
                Row::Code(f, row) => match row.line().map(|i| self.files[f].review.lines[i].kind) {
                    Some(LineKind::Added) => t.added,
                    Some(LineKind::Removed) => t.removed,
                    _ => continue,
                },
                Row::Choose(_) | Row::Part(..) => t.modified,
                _ => continue,
            };
            match marks.last_mut() {
                Some((r, c)) if r.end == at && *c == color => r.end += 1,
                _ => marks.push((at..at + 1, color)),
            }
        }
        let part = |(r, c): (Range<usize>, Hsla)| (r.start as f32 / all..r.end as f32 / all, c);
        self.marks = marks.into_iter().map(part).collect();
    }

    /// Lines on a row as (file, line).
    fn lines_of(&self, row: usize) -> Vec<(usize, usize)> {
        match self.rows.get(row) {
            Some(&Row::Code(f, ReviewRow::Line(i))) => vec![(f, i)],
            Some(&Row::Code(f, ReviewRow::Pair(l, r))) => {
                let mut v: Vec<_> = l.into_iter().chain(r).map(|i| (f, i)).collect();
                v.dedup();
                v
            }
            _ => vec![],
        }
    }

    fn hunk_of(&self, row: usize) -> Option<(usize, usize)> {
        match self.spot(row)? {
            Spot::Hunk(f, h) => Some((f, h)),
            Spot::Line(f, i) => Some((f, self.files[f].review.hunk_of(i)?)),
            Spot::File(_) => None,
        }
    }

    pub fn picked_rows(&self) -> Range<usize> {
        self.picked.map_or(0..0, |(a, b)| a.min(b)..a.max(b) + 1)
    }

    /// The changed lines among `lines`, as git operations want them.
    fn changed(&self, lines: impl Iterator<Item = (usize, usize)>) -> Vec<PickedLine> {
        lines
            .filter_map(|(f, i)| {
                let l = &self.files[f].review.lines[i];
                let (added, line) = match l.kind {
                    LineKind::Context => return None,
                    LineKind::Added => (true, l.new?),
                    LineKind::Removed => (false, l.old?),
                };
                Some(PickedLine {
                    added,
                    line,
                    text: l.text.clone(),
                })
            })
            .collect()
    }

    /// The selected changed lines, if the selection is in this hunk; else all of the hunk.
    pub fn chosen(&self, f: usize, h: usize) -> (Vec<PickedLine>, bool) {
        let all = self.files[f].review.hunk(h);
        let picked: Vec<_> = self.picked_rows().flat_map(|r| self.lines_of(r)).collect();
        let here = picked.iter().filter(|(g, i)| *g == f && all.contains(i));
        if self.changed(here.copied()).is_empty() {
            (self.changed(all.map(|i| (f, i))), false)
        } else {
            (self.changed(picked.into_iter()), true)
        }
    }

    /// Where the row with this number starts.
    fn below(&self, row: usize) -> Point<Pixels> {
        let list = &self.scroll.0.borrow().base_handle;
        let (area, moved) = (list.bounds(), list.offset());
        let y = area.top() + moved.y + px(row as f32 * self.theme.size.code_row + 4.);
        point(
            area.left() + px(90.),
            y.clamp(area.top(), area.bottom().max(area.top())),
        )
    }

    /// Asks for a comment on the selected lines.
    pub fn comment(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let picked = self.picked_rows().flat_map(|r| self.lines_of(r));
        let picked: Vec<_> = picked.collect();
        // One comment is about one file.
        let Some(&(f, ..)) = picked.first() else {
            return;
        };
        let lines = |new: bool| {
            let of = picked.iter().filter(|p| p.0 == f).filter_map(|&(f, i)| {
                let l = &self.files[f].review.lines[i];
                if new { l.new } else { l.old }
            });
            let of: Vec<u32> = of.collect();
            Some((*of.iter().min()? as usize, *of.iter().max()? as usize))
        };
        let mut path = self.files[f].path.clone();
        // An agent that works elsewhere finds it, too.
        if let Some(abs) = self.abs(&path) {
            path = abs.display().to_string();
        }
        let (mut about, label) = match (lines(true), lines(false)) {
            (Some((a, b)), _) if a == b => (format!("@{path}#L{a}"), lines_label(a, b)),
            (Some((a, b)), _) => (format!("@{path}#L{a}-{b}"), lines_label(a, b)),
            (None, Some((a, b))) => {
                let label = format!("Removed, {}", lines_label(a, b).to_lowercase());
                (format!("@{path} ({})", label.to_lowercase()), label)
            }
            _ => return,
        };
        if let DiffTarget::Commit(oid) = &self.target {
            about += &format!(" (as of commit {})", short(oid));
        }
        let at = at.unwrap_or_else(|| self.below(self.picked_rows().end));
        cx.emit(DiffEvent::Comment { about, label, at });
    }

    pub fn act(&mut self, f: usize, h: usize, discard: bool, cx: &mut Context<Self>) {
        let DiffTarget::File { path, staged } = &self.target else {
            return;
        };
        let (path, lines) = (path.clone(), self.chosen(f, h).0);
        cx.emit(match (staged, discard) {
            (true, _) => DiffEvent::Unstage(path, lines),
            (false, true) => DiffEvent::Discard(path, lines),
            (false, false) => DiffEvent::Stage(path, lines),
        });
    }

    pub fn is_stop(&self, row: usize) -> bool {
        matches!(
            self.rows.get(row),
            Some(Row::Code(_, ReviewRow::Hunk(_)) | Row::Choose(_))
        )
    }

    pub fn stop_at(&mut self, row: usize) {
        self.picked = Some((row, row));
        self.scroll_to(row, LEAD as f32 * self.theme.size.code_row);
    }

    /// Goes to the next or previous change or conflict, and past the last one to the next
    /// file.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let top = self.top();
        let seen = top..top + self.fits().max(1);
        // Where one looks: at what is selected, unless it was scrolled away.
        let at = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        let at = at.unwrap_or(if forward { top + LEAD } else { top });
        let to = if forward {
            (at + 1..self.rows.len()).find(|i| self.is_stop(*i))
        } else {
            (0..at.min(self.rows.len()))
                .rev()
                .find(|i| self.is_stop(*i))
        };
        match to {
            Some(i) => self.stop_at(i),
            None => {
                if let DiffTarget::File { .. } = self.target {
                    let land = if forward { Land::First } else { Land::Last };
                    cx.emit(DiffEvent::Next { forward, land });
                }
            }
        }
        cx.notify();
    }

    /// Goes to the next or previous file, of the commit or of all that changed.
    pub fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.many() {
            let land = Land::First;
            cx.emit(DiffEvent::Next { forward, land });
            return;
        }
        let top = self.top();
        let is_file = |i: &usize| matches!(self.rows[*i], Row::File(_));
        let to = if forward {
            (top + 1..self.rows.len()).find(is_file)
        } else {
            (0..top.min(self.rows.len())).rev().find(is_file)
        };
        if let Some(i) = to {
            self.picked = None;
            self.scroll_to(i, 0.);
            cx.notify();
        }
    }

    /// Shows more lines around the change that is selected, or in sight.
    fn more(&mut self, cx: &mut Context<Self>) {
        let seen = self.top()..self.top() + self.fits().max(1);
        let picked = self.picked.map(|p| p.1).filter(|r| seen.contains(r));
        let at = picked.or_else(|| seen.clone().find(|r| self.is_stop(*r)));
        let near = match at.or(Some(self.top())).and_then(|r| self.spot(r)) {
            Some(Spot::Hunk(f, h)) => Some((f, h)),
            Some(Spot::Line(f, i)) => self.files[f].review.nearest(i).map(|h| (f, h)),
            _ => None,
        };
        if let Some((f, h)) = near {
            self.picked = self.picked.or(at.map(|r| (r, r)));
            self.rearrange(|v| {
                v.files[f].review.show_around(h);
            });
            cx.notify();
        }
    }

    /// Opens the file at the line of a row.
    pub fn open_at(&self, row: usize, cx: &mut Context<Self>) {
        let (f, line) = match self.spot(row) {
            Some(Spot::File(f)) => (f, 0),
            Some(Spot::Hunk(f, h)) => (f, self.files[f].review.first_change(h)),
            Some(Spot::Line(f, i)) => (f, i),
            None => return,
        };
        let file = &self.files[f];
        let number = file.review.new_number(line) as usize;
        cx.emit(DiffEvent::Open(file.path.clone(), number.saturating_sub(1)));
    }

    /// The selected lines, as they are now; removed ones only by themselves.
    pub fn copied(&self) -> String {
        let lines = self.picked_rows().flat_map(|r| self.lines_of(r));
        review::copied(lines.map(|(f, i)| &self.files[f].review.lines[i]))
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if m.platform || m.control {
            return;
        }
        let staged = matches!(self.target, DiffTarget::File { staged: true, .. });
        let conflicts = !self.choices.is_empty();
        match e.keystroke.key.as_str() {
            "n" => self.step(!m.shift, cx),
            "]" => self.step_file(true, cx),
            "[" => self.step_file(false, cx),
            "v" if !conflicts => self.choose_split(!self.split, cx),
            "f" if !conflicts => self.choose_whole(!self.style.whole_file, cx),
            "e" if !conflicts => self.more(cx),
            "c" => self.comment(None, cx),
            "enter" | "o" => {
                if let Some((_, row)) = self.picked {
                    match self.rows.get(row) {
                        Some(&Row::Code(f, ReviewRow::Fold(n))) => {
                            self.unfold(f, n, Show::All, cx);
                        }
                        _ => self.open_at(row, cx),
                    }
                }
            }
            key @ ("up" | "down") => {
                let (anchor, head) = self.picked.unwrap_or((self.top(), self.top()));
                let last = self.rows.len().saturating_sub(1);
                let head = if key == "up" {
                    head.saturating_sub(1)
                } else {
                    (head + 1).min(last)
                };
                self.picked = Some((if m.shift { anchor } else { head }, head));
                self.scroll.scroll_to_item(head, ScrollStrategy::Nearest);
                cx.notify();
            }
            key @ ("left" | "right") => {
                let by = 8. * self.char();
                self.scroll_across(self.left + if key == "left" { -by } else { by });
                cx.notify();
            }
            "escape" => {
                self.picked = None;
                cx.notify();
            }
            key @ ("s" | "u" | "d") => {
                let fits = (key == "u") == staged;
                let hunk = self.picked.and_then(|(_, r)| self.hunk_of(r));
                if let Some((f, h)) = hunk.filter(|_| fits) {
                    self.act(f, h, key == "d", cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let DiffTarget::Conflicts(path) = &self.target {
            cx.emit(DiffEvent::Resolve {
                path: path.clone(),
                text: hefest_diff::resolve(&self.segments, &self.choices),
                done: self.choices.iter().all(|c| *c != Resolution::Unresolved),
            });
        }
    }
}
