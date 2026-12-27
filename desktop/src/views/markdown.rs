//! Drawing Markdown: one element for each block of the text.

use std::collections::HashMap;
use std::ops::Range;

use gpui::{
    AnyElement, ClipboardItem, Context, CursorStyle, Div, Entity, FontStyle, FontWeight,
    HighlightStyle, InteractiveText, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    SharedString, StrikethroughStyle, StyledText, TextLayout, UnderlineStyle, combine_highlights,
    div, img, prelude::*, px, relative,
};
use hefest_editor::Hl;
use hefest_preview::markdown::{self, Align, Block, Text};
use unicode_segmentation::UnicodeSegmentation;

use crate::base::theme::Theme;
use crate::base::ui::{icon_button, tip};
use crate::views::preview::{Beside, PreviewEvent, PreviewView};

/// Longer lines are hard to read.
pub const WIDEST: f32 = 820.;
/// Around the text.
pub const MARGIN: f32 = 28.;

/// Columns of a table with no more letters are never broken.
const SHORT: f32 = 14.;

type Colors = Vec<(Range<usize>, Hl)>;

/// A text ready to draw.
#[derive(Default)]
pub struct Doc {
    /// Each with the line it begins at.
    pub blocks: Vec<(usize, Block)>,
    /// The colours of its code, by language and code.
    colors: HashMap<(String, String), Colors>,
}

impl Doc {
    /// Takes a while.
    pub fn new(text: &str) -> Self {
        let blocks = markdown::blocks(text);
        let mut colors = HashMap::new();
        for (_, block) in &blocks {
            for (lang, code) in markdown::codes(std::slice::from_ref(block)) {
                let of = hefest_editor::syntax::color_code(lang, code);
                colors.insert((lang.to_string(), code.to_string()), of);
            }
        }
        Self { blocks, colors }
    }

    pub fn heading(&self, name: &str) -> Option<usize> {
        let name = name.to_lowercase();
        self.blocks
            .iter()
            .position(|(_, b)| matches!(b, Block::Heading { anchor, .. } if *anchor == name))
    }

    /// The block that shows this line.
    pub fn block_at(&self, line: usize) -> Option<usize> {
        let after = self.blocks.partition_point(|(from, _)| *from <= line);
        (!self.blocks.is_empty()).then(|| after.saturating_sub(1))
    }
}

/// A view with Markdown in it.
pub trait Reads: Sized + 'static {
    /// A picture the text shows.
    fn picture(&mut self, file: &str, width: Option<u32>, cx: &mut Context<Self>) -> Beside;
    /// A link was clicked.
    fn follow(&mut self, to: &str, cx: &mut Context<Self>);
    /// Whether words can be marked with the mouse here, and which are.
    fn marking(&self) -> Marks {
        Marks::Never
    }
    fn mark(&mut self, _: Marking, _: &mut Context<Self>) {}
}

/// Words of one text that are marked with the mouse.
#[derive(Debug, Clone, PartialEq)]
pub struct Marking {
    /// The text's name in its view.
    pub of: SharedString,
    /// Bytes of it: where it began, and where the mouse is.
    pub from: usize,
    pub to: usize,
    pub words: String,
    /// Where on the screen that is.
    pub at: Point<Pixels>,
}

impl Marking {
    pub fn range(&self) -> Range<usize> {
        self.from.min(self.to)..self.from.max(self.to)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Marks {
    Never,
    None,
    Words(Marking),
}

/// All of a text, as part of another view. `name` tells it from the others there.
pub fn draw_all<V: Reads>(
    view: &mut V,
    doc: &Doc,
    name: usize,
    t: Theme,
    cx: &mut Context<V>,
) -> Div {
    draw_sized(view, doc, name, t.size.text, t, cx)
}

/// The same with letters of another size.
pub fn draw_sized<V: Reads>(
    view: &mut V,
    doc: &Doc,
    name: usize,
    text: f32,
    t: Theme,
    cx: &mut Context<V>,
) -> Div {
    let mut pen = Pen {
        t,
        text,
        tight: true,
        marks: view.marking(),
        doc,
        view: cx.entity(),
        item: name,
        n: 0,
    };
    let blocks = doc.blocks.iter().map(|(_, b)| pen.block(b, view, cx));
    let blocks: Vec<_> = blocks.collect();
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .min_w_0()
        .text_size(px(text))
        .line_height(relative(1.5))
        .children(blocks)
}

/// Block `i`, in the middle of the pane.
pub fn draw(view: &mut PreviewView, i: usize, cx: &mut Context<PreviewView>) -> AnyElement {
    let doc = view.doc.clone();
    let Some((_, block)) = doc.blocks.get(i) else {
        return div().into_any_element();
    };
    let t = view.theme;
    let last = i + 1 == doc.blocks.len();
    let mut pen = Pen {
        t,
        text: t.size.code + 1.,
        tight: false,
        marks: Marks::Never,
        doc: &doc,
        view: cx.entity(),
        item: i,
        n: 0,
    };
    // More room above a heading than below: it belongs to what follows.
    let above = match block {
        _ if i == 0 => MARGIN,
        Block::Heading { level: 1 | 2, .. } => 26.,
        Block::Heading { .. } => 20.,
        _ => 12.,
    };
    div()
        .flex()
        .justify_center()
        .w_full()
        .px(px(MARGIN))
        .pt(px(above))
        .when(last, |d| d.pb(px(MARGIN * 2.)))
        .text_size(px(pen.text))
        .line_height(relative(1.6))
        .text_color(t.text)
        .child(
            div()
                .w_full()
                .max_w(px(WIDEST))
                .child(pen.block(block, view, cx)),
        )
        .into_any_element()
}

struct Pen<'a, V> {
    t: Theme,
    text: f32,
    /// Among other things, where headings are not to be larger than those.
    tight: bool,
    marks: Marks,
    doc: &'a Doc,
    view: Entity<V>,
    item: usize,
    /// Counts what needs a name of its own.
    n: usize,
}

impl<V: Reads> Pen<'_, V> {
    fn id(&mut self, what: &str) -> SharedString {
        self.n += 1;
        format!("{what}-{}-{}", self.item, self.n).into()
    }

    fn all(&mut self, blocks: &[Block], view: &mut V, cx: &mut Context<V>) -> Vec<AnyElement> {
        blocks.iter().map(|b| self.block(b, view, cx)).collect()
    }

    fn block(&mut self, block: &Block, view: &mut V, cx: &mut Context<V>) -> AnyElement {
        let t = self.t;
        match block {
            Block::Heading { level, text, .. } => {
                let size = match level {
                    1 if self.tight => 1.15,
                    _ if self.tight => 1.,
                    1 => 1.75,
                    2 => 1.4,
                    3 => 1.2,
                    4 => 1.05,
                    _ => 1.,
                };
                div()
                    .text_size(px((self.text * size).round()))
                    .line_height(relative(1.3))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(*level > 5, |d| d.text_color(t.dim))
                    .when(*level < 3 && !self.tight, |d| {
                        d.pb(px(8.)).border_b_1().border_color(t.line)
                    })
                    .child(self.words(text))
                    .into_any_element()
            }
            Block::Text(text) => self.words(text),
            Block::Code { lang, code } => self.code(lang, code),
            Block::Quote { kind, blocks } => {
                let color = match kind {
                    Some("Warning") => t.modified,
                    Some("Caution") => t.removed,
                    Some("Tip") => t.added,
                    Some(_) => t.steel,
                    None => t.edge,
                };
                let inside = self.all(blocks, view, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .pl_4()
                    .border_l_2()
                    .border_color(color)
                    .when(kind.is_none(), |d| d.text_color(t.dim))
                    .children(kind.map(|k| {
                        div()
                            .text_color(color)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(k)
                    }))
                    .children(inside)
                    .into_any_element()
            }
            Block::List { start, items } => {
                let wide = match start {
                    Some(n) => {
                        let digits = (n + items.len() as u64).to_string().len() as f32;
                        self.text * (0.9 + 0.62 * digits)
                    }
                    None => self.text * 1.4,
                };
                let rows = items.iter().enumerate().map(|(i, item)| {
                    let sign = match (item.done, start) {
                        (Some(done), _) => self.tick(done),
                        (_, Some(n)) => div()
                            .text_color(t.dim)
                            .child(format!("{}.", n.saturating_add(i as u64)))
                            .into_any_element(),
                        _ => div().text_color(t.dim).child("•").into_any_element(),
                    };
                    let inside = self.all(&item.blocks, view, cx);
                    div()
                        .flex()
                        .items_start()
                        .child(div().flex_none().w(px(wide)).child(sign))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.))
                                .children(inside),
                        )
                });
                let rows: Vec<_> = rows.collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pl(px(4.))
                    .children(rows)
                    .into_any_element()
            }
            Block::Table { align, rows } => self.table(align, rows),
            Block::Picture { file, alt, width } => match view.picture(file, *width, cx) {
                Beside::Here(image, w, h) => img(image)
                    .id(self.id("picture"))
                    .w(px(w))
                    .max_w_full()
                    .when(w <= WIDEST, |d| d.h(px(h)))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element(),
                Beside::Coming => div().h(px(self.text * 2.)).into_any_element(),
                Beside::Missing => div()
                    .text_color(t.faint)
                    .child(format!("{alt} ({file} cannot be shown)"))
                    .into_any_element(),
            },
            Block::Rule => div()
                .my_2()
                .h(px(1.))
                .w_full()
                .bg(t.edge)
                .into_any_element(),
        }
    }

    fn tick(&self, done: bool) -> AnyElement {
        let t = self.t;
        let side = (self.text * 0.95 / 2.).round() * 2.;
        div()
            .flex()
            .items_center()
            // As high as a line, so the box stands in its middle.
            .h(px((self.text * 1.6).round()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(side))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if done { t.accent } else { t.edge })
                    .when(done, |d| {
                        d.bg(t.accent)
                            .text_size(px(self.text * 0.7))
                            .line_height(px(side - 2.))
                            .text_color(t.on_accent)
                            .child("✓")
                    }),
            )
            .into_any_element()
    }

    /// Text with its looks. Links can be clicked.
    fn words(&mut self, text: &Text) -> AnyElement {
        let t = self.t;
        let looks = text.spans.iter().map(|s| {
            let look = HighlightStyle {
                color: s.link.as_ref().map(|_| t.steel),
                font_weight: s.style.bold.then_some(FontWeight::BOLD),
                font_style: s.style.italic.then_some(FontStyle::Italic),
                background_color: s.style.code.then_some(t.active),
                underline: s.link.as_ref().map(|_| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(t.steel.opacity(0.4)),
                    wavy: false,
                }),
                strikethrough: s.style.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
                ..HighlightStyle::default()
            };
            (s.at.clone(), look)
        });
        let name = self.id("words");
        let marked = match &self.marks {
            Marks::Words(m) if m.of == name => m.range(),
            _ => 0..0,
        };
        // Its text may have changed since.
        let whole = text.text.get(marked.clone()).is_some();
        let marked = Some(marked).filter(|r| whole && !r.is_empty());
        let marked = marked.map(|r| {
            let back = HighlightStyle {
                background_color: Some(t.selection),
                ..HighlightStyle::default()
            };
            (r, back)
        });
        let looks = combine_highlights(looks, marked);
        let code = text.spans.iter().filter(|s| s.style.code);
        let mono = code.map(|s| (s.at.clone(), SharedString::from(t.size.mono)));
        let styled = StyledText::new(text.text.clone())
            .with_highlights(looks.collect::<Vec<_>>())
            .with_font_family_overrides(mono.collect::<Vec<_>>());
        let links: Vec<(Range<usize>, String)> = text
            .spans
            .iter()
            .filter_map(|s| Some((s.at.clone(), s.link.clone()?)))
            .collect();
        let layout = styled.layout().clone();
        if links.is_empty() {
            return self.markable(name, &text.text, layout, styled.into_any_element());
        }
        let (ranges, targets): (Vec<_>, Vec<_>) = links.iter().cloned().unzip();
        let view = self.view.clone();
        let linked = InteractiveText::new(self.id("links"), styled)
            .on_click(ranges, move |i, _, cx| {
                if let Some(to) = targets.get(i) {
                    view.update(cx, |v, cx| v.follow(to, cx));
                }
            })
            // Where it leads, before it is clicked.
            .tooltip(move |at, window, cx| {
                let (_, to) = links.iter().find(|(r, _)| r.contains(&at))?;
                Some(tip(to.clone(), "", t)(window, cx))
            })
            .into_any_element();
        self.markable(name, &text.text, layout, linked)
    }

    /// The same, for the mouse to mark words in, where the view takes them.
    fn markable(
        &self,
        of: SharedString,
        text: &str,
        layout: TextLayout,
        drawn: AnyElement,
    ) -> AnyElement {
        if self.marks == Marks::Never {
            return drawn;
        }
        let text = SharedString::from(text.to_string());
        let begun = (layout.clone(), text.clone(), of.clone(), self.view.clone());
        let view = self.view.clone();
        let place = |layout: &TextLayout, at| match layout.index_for_position(at) {
            Ok(i) | Err(i) => i,
        };
        let marking = |of: &SharedString, text: &str, from: usize, to: usize, at| Marking {
            words: text
                .get(from.min(to)..from.max(to))
                .unwrap_or_default()
                .into(),
            of: of.clone(),
            from,
            to,
            at,
        };
        div()
            .cursor(CursorStyle::IBeam)
            .child(drawn)
            .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                let (layout, text, of, view) = &begun;
                let i = place(layout, e.position);
                // Twice: the word that is there.
                let mut words = text.split_word_bound_indices();
                let word =
                    words.find(|(at, w)| e.click_count == 2 && (*at..at + w.len()).contains(&i));
                let (from, to) = word.map_or((i, i), |(at, w)| (at, at + w.len()));
                let marked = marking(of, text, from, to, e.position);
                view.update(cx, |v, cx| v.mark(marked, cx));
            })
            .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
                let Marks::Words(m) = view.read(cx).marking() else {
                    return;
                };
                let to = place(&layout, e.position);
                if e.dragging() && m.of == of && m.to != to {
                    let marked = marking(&of, &text, m.from, to, e.position);
                    view.update(cx, |v, cx| v.mark(marked, cx));
                }
            })
            .into_any_element()
    }

    fn code(&mut self, lang: &str, code: &str) -> AnyElement {
        let t = self.t;
        let colors = self.doc.colors.get(&(lang.to_string(), code.to_string()));
        let looks = colors.into_iter().flatten();
        let looks = looks.map(|(at, hl)| (at.clone(), HighlightStyle::color(t.syntax(*hl))));
        let looks: Vec<_> = looks.collect();
        let (group, copied) = (self.id("group"), code.to_string());
        div()
            .relative()
            .group(group.clone())
            .rounded(px(6.))
            .bg(t.active.opacity(0.6))
            .child(
                div()
                    .id(self.id("code"))
                    .overflow_x_scroll()
                    .px_4()
                    .py_3()
                    .font_family(t.size.mono)
                    .text_size(px(t.size.code))
                    .line_height(px(t.size.code_row))
                    .whitespace_nowrap()
                    .child(StyledText::new(code.to_string()).with_highlights(looks)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(5.))
                    .right(px(5.))
                    .invisible()
                    .group_hover(group, |d| d.visible())
                    .rounded(px(5.))
                    .bg(t.popup)
                    .child(
                        icon_button(self.id("copy"), "copy", t)
                            .tooltip(tip("Copy", "", t))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            }),
                    ),
            )
            .into_any_element()
    }

    fn table(&mut self, align: &[Align], rows: &[Vec<Text>]) -> AnyElement {
        let t = self.t;
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        // As wide as the longest thing in it, within reason. Where there is no room for all,
        // the long ones give way.
        let longest = |c: usize| {
            let cells = rows.iter().filter_map(|r| r.get(c));
            let long = cells.map(|w| w.text.chars().count()).max().unwrap_or(0);
            long.clamp(2, 60) as f32
        };
        let letters: Vec<f32> = (0..columns).map(longest).collect();
        let wide: Vec<f32> = letters.iter().map(|n| n * self.text * 0.64 + 26.).collect();
        let most: f32 = wide.iter().sum::<f32>() + 2.;
        let draw = rows.iter().enumerate().map(|(i, row)| {
            let cells = (0..columns).map(|c| {
                let words = row.get(c).map(|w| self.words(w));
                div()
                    .flex()
                    .w(px(wide[c]))
                    .min_w_0()
                    .when(letters[c] <= SHORT, |d| d.flex_none())
                    .px_3()
                    .py_1p5()
                    .when(c > 0, |d| d.border_l_1().border_color(t.line))
                    .map(|d| match align.get(c) {
                        Some(Align::Right) => d.justify_end(),
                        Some(Align::Center) => d.justify_center(),
                        _ => d,
                    })
                    .children(words.map(|w| div().min_w_0().child(w)))
            });
            let cells: Vec<_> = cells.collect();
            div()
                .flex()
                .w_full()
                .when(i == 0, |d| d.bg(t.hover).font_weight(FontWeight::SEMIBOLD))
                .when(i > 0, |d| d.border_t_1().border_color(t.line))
                .children(cells)
        });
        let draw: Vec<_> = draw.collect();
        div()
            .w_full()
            .max_w(px(most))
            .rounded(px(6.))
            .border_1()
            .border_color(t.line)
            .overflow_hidden()
            .children(draw)
            .into_any_element()
    }
}

impl Reads for PreviewView {
    fn picture(&mut self, file: &str, width: Option<u32>, cx: &mut Context<Self>) -> Beside {
        self.beside(file, width, cx)
    }

    /// Those that do something else than lead somewhere do nothing.
    fn follow(&mut self, to: &str, cx: &mut Context<Self>) {
        if hefest_sys::outside::is_web(to) {
            return cx.emit(PreviewEvent::Web(to.to_string()));
        }
        if let Some((path, heading)) = self.target(to) {
            cx.emit(PreviewEvent::Open(path, heading));
        }
    }
}
