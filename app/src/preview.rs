//! Files shown as what they are, in a tab: pictures, SVG, PDF and Markdown.
//!
//! What it takes to read them is in `hefest-preview`, which does it in a process of its own.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    ListAlignment, ListOffset, ListState, MouseButton, MouseMoveEvent, Pixels, Point, RenderImage,
    ScrollEvent, ScrollHandle, SharedString, Size, Window, canvas, div, img, list, point,
    prelude::*, px,
};
use hefest_core::model::preview::Preview;
use hefest_core::{Axis, PaneId};
use hefest_preview::{About, MOST_BYTES, Picture, Reader, markdown};

use crate::actions::{EditorZoomIn, EditorZoomOut, EditorZoomReset};
use crate::editor_view::zoom_action;
use crate::markdown_view::{self, Doc};
use crate::panes::Item;
use crate::settings::Turns;
use crate::theme::Theme;
use crate::ui::{button, icon_button, tip};
use crate::workspace::Workspace;

/// Around a picture, and between the pages of a PDF.
const MARGIN: f32 = 16.;
/// A page fills its pane up to this width.
const PAGE: f32 = 960.;
/// A small drawing is shown this large.
const DRAWING: f32 = 360.;
/// How high a block of a text is, until it is seen.
const BLOCK: Pixels = px(64.);
/// Points of paper to pixels of a screen.
const POINT: f32 = 96. / 72.;
const ZOOM: std::ops::RangeInclusive<f32> = 0.05..=16.;
const STEP: f32 = 1.25;
/// Painted pages that are kept.
const KEPT: usize = 8;
/// The squares behind what can be seen through.
const CHECKS: u32 = 16;

pub enum PreviewEvent {
    /// Edit it as text.
    Text,
    /// A link to a file and a heading in it was clicked.
    Open(PathBuf, String),
    /// A link to the web was.
    Web(String),
}

struct Painted {
    width: u32,
    image: Arc<RenderImage>,
}

/// What a text shows of a picture.
#[derive(Clone)]
pub enum Beside {
    Coming,
    /// With its size.
    Here(Arc<RenderImage>, f32, f32),
    Missing,
}

pub struct PreviewView {
    /// Empty: the text is in no file.
    path: PathBuf,
    kind: Preview,
    /// Part of another view, without a bar of its own.
    bare: bool,
    /// Links and pictures lead nowhere outside of it.
    root: PathBuf,
    bytes: usize,
    error: Option<SharedString>,
    /// Which loading is the latest.
    turn: usize,
    /// A text that came while another was being read.
    next: Option<String>,
    reading: bool,
    // Pictures and pages.
    reader: Option<Arc<Mutex<Reader>>>,
    about: About,
    painted: BTreeMap<usize, Painted>,
    /// Pages to paint, and how wide.
    wanted: BTreeMap<usize, u32>,
    painting: bool,
    old: Vec<Arc<RenderImage>>,
    /// None: as fits.
    zoom: Option<f32>,
    turns: Turns,
    pane: Size<Pixels>,
    dragged: Option<Point<Pixels>>,
    // Markdown.
    pub doc: Arc<Doc>,
    pub pictures: HashMap<String, Beside>,
    queue: Vec<(String, Option<u32>)>,
    /// The heading or line to go to once it is there.
    go: Option<Go>,
    list: ListState,
    scroll: ScrollHandle,
    focus: FocusHandle,
    pub theme: Theme,
}

#[derive(Clone)]
pub enum Go {
    Heading(String),
    Line(usize),
}

impl EventEmitter<PreviewEvent> for PreviewView {}

impl Focusable for PreviewView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn pixels(p: Picture) -> Option<image::RgbaImage> {
    let mut rgba = p.rgba;
    // The graphics card wants blue first.
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    image::RgbaImage::from_raw(p.width, p.height, rgba)
}

fn still(p: Picture) -> Option<Arc<RenderImage>> {
    let frame = image::Frame::new(pixels(p)?);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

fn open(kind: Preview, bytes: &[u8]) -> Result<(Reader, About), String> {
    if cfg!(test) {
        return Err("tests are not the app, which would read it".into());
    }
    let hefest = std::env::current_exe().map_err(|e| e.to_string())?;
    Reader::open(&hefest, kind, bytes)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    hefest_sys::files::read(path, MOST_BYTES).map_err(|e| e.to_string())
}

impl PreviewView {
    pub fn new(
        path: PathBuf,
        kind: Preview,
        root: PathBuf,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            let painted = std::mem::take(&mut this.painted);
            let beside = this.pictures.drain().filter_map(|(_, p)| match p {
                Beside::Here(image, ..) => Some(image),
                _ => None,
            });
            let all = painted.into_values().map(|p| p.image).chain(beside);
            for image in all.chain(std::mem::take(&mut this.old)) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            path,
            kind,
            bare: false,
            root,
            bytes: 0,
            error: None,
            turn: 0,
            next: None,
            reading: false,
            reader: None,
            about: About::default(),
            painted: BTreeMap::new(),
            wanted: BTreeMap::new(),
            painting: false,
            old: Vec::new(),
            zoom: None,
            turns: Turns::default(),
            pane: Size::default(),
            dragged: None,
            doc: Arc::default(),
            pictures: HashMap::new(),
            queue: Vec::new(),
            go: None,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            theme,
        }
    }

    /// A text inside of another view. Its links lead to files if it is in one itself.
    pub fn within(path: PathBuf, root: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(path, Preview::Markdown, root, theme, cx);
        view.bare = true;
        view
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where a link leads, if that is in this folder.
    pub fn target(&self, link: &str) -> Option<(PathBuf, String)> {
        let in_file = !self.path.as_os_str().is_empty();
        in_file.then(|| markdown::beside(&self.path, &self.root, link))?
    }

    pub fn kind(&self) -> Preview {
        self.kind
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.list.remeasure();
        cx.notify();
    }

    pub fn go(&mut self, to: Go, cx: &mut Context<Self>) {
        self.go = Some(to);
        self.arrive();
        cx.notify();
    }

    fn arrive(&mut self) {
        let at = match &self.go {
            Some(Go::Heading(name)) => self.doc.heading(name),
            Some(Go::Line(line)) => self.doc.block_at(*line),
            None => None,
        };
        if let Some(item_ix) = at {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
            self.go = None;
        } else if !self.doc.blocks.is_empty() {
            self.go = None;
        }
    }

    // ---- reading -----------------------------------------------------------------------

    /// Shows what is in the file, or `text`, which is not saved yet. A file that did not change
    /// stays as it is.
    pub fn load(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        if self.reading && text.is_some() {
            // Typing is faster than reading: only the latest counts.
            self.next = text;
            return;
        }
        self.reading = true;
        self.next = None;
        self.turn += 1;
        let (turn, path, kind) = (self.turn, self.path.clone(), self.kind);
        let work = cx.background_executor().spawn(async move {
            let bytes = match text {
                Some(text) => text.into_bytes(),
                None => read(&path)?,
            };
            let len = bytes.len();
            if kind == Preview::Markdown {
                if len > markdown::MOST {
                    return Err("it is too long to show".into());
                }
                let doc = Doc::new(&String::from_utf8_lossy(&bytes));
                return Ok((len, Some(doc), None));
            }
            open(kind, &bytes).map(|r| (len, None, Some(r)))
        });
        cx.spawn(async move |this, cx| {
            let got: Result<_, String> = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.turn != turn {
                    return;
                }
                this.reading = false;
                match got {
                    Ok((len, doc, reader)) => {
                        this.bytes = len;
                        this.error = None;
                        if let Some(doc) = doc {
                            this.show_doc(doc);
                        }
                        if let Some((reader, about)) = reader {
                            this.show_pages(reader, about, cx);
                        }
                    }
                    Err(e) => this.error = Some(e.into()),
                }
                if let Some(text) = this.next.take() {
                    this.load(Some(text), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_doc(&mut self, doc: Doc) {
        let at = self.list.logical_scroll_top();
        self.list.reset_with_uniform_height(doc.blocks.len(), BLOCK);
        self.list.scroll_to(at);
        self.doc = Arc::new(doc);
        self.arrive();
    }

    fn show_pages(&mut self, reader: Reader, about: About, cx: &mut Context<Self>) {
        // The old ones stay until the new ones are there.
        for p in self.painted.values_mut() {
            p.width = 0;
        }
        self.about = about;
        self.lay_out(1.);
        self.reader = Some(Arc::new(Mutex::new(reader)));
        self.painting = false;
        self.wanted.clear();
        if !self.about.frames.is_empty() {
            self.paint_moving(cx);
        }
    }

    /// The file changed on disk. The pictures a text shows may have too.
    pub fn changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if path == self.path {
            return self.load(None, cx);
        }
        let beside = |f: &String| {
            let to = self.target(f);
            to.is_some_and(|(p, _)| p == path)
        };
        let gone: Vec<String> = self
            .pictures
            .keys()
            .filter(|f| beside(f))
            .cloned()
            .collect();
        for file in gone {
            if let Some(Beside::Here(image, ..)) = self.pictures.remove(&file) {
                self.old.push(image);
            }
            cx.notify();
        }
    }

    // ---- painting ----------------------------------------------------------------------

    /// All pictures of a moving one, once.
    fn paint_moving(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = self.reader.clone() else {
            return;
        };
        self.painting = true;
        let (turn, frames) = (self.turn, self.about.frames.clone());
        let width = self.about.pages.first().map_or(1, |p| p.0 as u32);
        let work = cx.background_executor().spawn(async move {
            let mut reader = reader.lock().map_err(|e| e.to_string())?;
            let mut all = Vec::new();
            for (i, ms) in frames.into_iter().enumerate() {
                let mut p = reader.paint(i, width)?;
                p.on_checks(CHECKS);
                let wait = image::Delay::from_saturating_duration(Duration::from_millis(ms.into()));
                let picture = pixels(p).ok_or("no picture")?;
                all.push(image::Frame::from_parts(picture, 0, 0, wait));
            }
            Ok(Arc::new(RenderImage::new(all)))
        });
        self.when_painted(turn, 0, u32::MAX, work, cx);
    }

    fn when_painted(
        &self,
        turn: usize,
        page: usize,
        width: u32,
        work: gpui::Task<Result<Arc<RenderImage>, String>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let got = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.turn != turn {
                    return;
                }
                this.painting = false;
                match got {
                    Ok(image) => {
                        let old = this.painted.insert(page, Painted { width, image });
                        this.old.extend(old.map(|p| p.image));
                        this.clear_up(page);
                    }
                    Err(e) => {
                        this.reader = None;
                        this.error = Some(e.into());
                    }
                }
                this.paint_next(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Lets go of pages far from `page`.
    fn clear_up(&mut self, page: usize) {
        while self.painted.len() > KEPT {
            let far = self
                .painted
                .keys()
                .copied()
                .max_by_key(|p| p.abs_diff(page));
            let gone = far.and_then(|p| self.painted.remove(&p));
            self.old.extend(gone.map(|p| p.image));
        }
    }

    /// Asks for a page of this width in pixels of the screen, unless it is there.
    fn want(&mut self, page: usize, width: u32, cx: &mut Context<Self>) {
        let there = self.painted.get(&page).is_some_and(|p| {
            // A picture file has no more to give than all of its pixels.
            p.width == width || p.width == u32::MAX
        });
        if !there {
            self.wanted.insert(page, width);
            self.paint_next(cx);
        }
    }

    fn paint_next(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = self.reader.clone().filter(|_| !self.painting) else {
            return;
        };
        let Some((page, width)) = self.wanted.pop_first() else {
            return;
        };
        self.painting = true;
        let whole = self.about.pages.get(page).map_or(0, |p| p.0 as u32);
        let all = self.kind == Preview::Picture && width >= whole;
        let work = cx.background_executor().spawn(async move {
            let mut reader = reader.lock().map_err(|e| e.to_string())?;
            let mut p = reader.paint(page, width)?;
            p.on_checks(CHECKS);
            still(p).ok_or_else(|| "no picture".into())
        });
        let width = if all { u32::MAX } else { width };
        self.when_painted(self.turn, page, width, work, cx);
    }

    /// A picture of a text, asked for when it is first seen.
    pub fn beside(&mut self, file: &str, width: Option<u32>, cx: &mut Context<Self>) -> Beside {
        if let Some(p) = self.pictures.get(file) {
            return p.clone();
        }
        self.pictures.insert(file.to_string(), Beside::Coming);
        self.queue.push((file.to_string(), width));
        if self.queue.len() == 1 {
            self.fetch_beside(cx);
        }
        Beside::Coming
    }

    fn fetch_beside(&mut self, cx: &mut Context<Self>) {
        let Some((file, wide)) = self.queue.first().cloned() else {
            return;
        };
        let path = self.target(&file).map(|p| p.0);
        let work = cx.background_executor().spawn(async move {
            let path = path.ok_or("it is not in this folder")?;
            let kind = Preview::of(&path).ok_or("it is not a picture")?;
            let (mut reader, about) = open(kind, &read(&path)?)?;
            let (w, h) = *about.pages.first().ok_or("it is empty")?;
            let shown = wide.map_or(w, |w| w as f32).min(PAGE);
            let picture = reader.paint(0, (shown * 2.).ceil() as u32)?;
            let image = still(picture).ok_or("no picture")?;
            Ok((image, shown, h * shown / w.max(1.)))
        });
        cx.spawn(async move |this, cx| {
            let got: Result<_, String> = work.await;
            let _ = this.update(cx, |this, cx| {
                this.queue.retain(|q| q.0 != file);
                let got = match got {
                    Ok((image, w, h)) => Beside::Here(image, w, h),
                    Err(_) => Beside::Missing,
                };
                this.pictures.insert(file, got);
                this.list.remeasure();
                this.fetch_beside(cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- moving ------------------------------------------------------------------------

    /// How large the first page is drawn when nobody zoomed.
    fn fit(&self) -> f32 {
        let Some(&(w, h)) = self.about.pages.first() else {
            return 1.;
        };
        let (w, h) = (w.max(1.), h.max(1.));
        let wide = (f32::from(self.pane.width) - 2. * MARGIN).max(40.);
        let high = (f32::from(self.pane.height) - 2. * MARGIN).max(40.);
        match self.kind {
            // The widest page: they all lie on one strip.
            Preview::Pdf => {
                let widest = self.about.pages.iter().fold(1f32, |a, p| a.max(p.0));
                wide.min(PAGE) / widest / POINT
            }
            Preview::Vector => {
                let whole = (wide / w).min(high / h);
                whole.min((DRAWING / w.max(h)).max(1.))
            }
            _ => (wide / w).min(high / h).min(1.),
        }
    }

    /// The strip after its pages or blocks changed in size, `by` times.
    fn lay_out(&self, by: f32) {
        if self.kind != Preview::Pdf {
            return self.list.remeasure();
        }
        // Pages not seen yet are taken to be like the first: the scroll bar is right at once.
        let first = self.about.pages.first().map_or(0., |p| p.1);
        let high = first * POINT * self.scale() + MARGIN;
        let mut top = self.list.logical_scroll_top();
        top.offset_in_item *= by;
        let count = self.about.pages.len();
        self.list.reset_with_uniform_height(count, px(high));
        self.list.scroll_to(top);
    }

    pub fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fit())
    }

    /// `at`: what lies at this place of the window stays there.
    fn zoom_to(&mut self, zoom: Option<f32>, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let before = self.scale();
        self.zoom = zoom.map(|z| z.clamp(*ZOOM.start(), *ZOOM.end()));
        let by = self.scale() / before.max(1e-3);
        self.lay_out(by);
        let area = self.scroll.bounds();
        let at = at.unwrap_or_else(|| area.center()) - area.origin;
        let old = self.scroll.offset();
        let new = |old: Pixels, at: Pixels| ((old - at) * by + at).min(px(0.));
        self.scroll
            .set_offset(point(new(old.x, at.x), new(old.y, at.y)));
        cx.notify();
    }

    fn step(&mut self, larger: bool, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let by = if larger { STEP } else { 1. / STEP };
        self.zoom_to(Some(self.scale() * by), at, cx);
    }

    fn scroll_by(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.is_strip() {
            self.list.scroll_by(px(y));
        } else {
            let to = self.scroll.offset() - point(px(0.), px(y));
            self.scroll.set_offset(to.min(&Point::default()));
        }
        let to = self.scroll.offset() - point(px(x), px(0.));
        self.scroll.set_offset(to.min(&Point::default()));
        cx.notify();
    }

    /// A long strip of pages or blocks, not one picture.
    fn is_strip(&self) -> bool {
        matches!(self.kind, Preview::Pdf | Preview::Markdown)
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.platform || e.keystroke.modifiers.control {
            return;
        }
        let page = (f32::from(self.pane.height) - 60.).max(40.);
        let (x, y) = match e.keystroke.key.as_str() {
            "up" | "k" => (0., -60.),
            "down" | "j" => (0., 60.),
            "left" | "h" => (-60., 0.),
            "right" | "l" => (60., 0.),
            "pageup" => (0., -page),
            "pagedown" => (0., page),
            "space" if e.keystroke.modifiers.shift => (0., -page),
            "space" => (0., page),
            "home" => (0., -1e7),
            "end" if self.is_strip() => {
                self.list.scroll_to_end();
                (0., 0.)
            }
            _ => return,
        };
        cx.stop_propagation();
        self.scroll_by(x, y, cx);
    }

    fn on_wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !e.modifiers.secondary(cx) {
            return;
        }
        cx.stop_propagation();
        let Some(up) = self.turns.turn(e.delta) else {
            return;
        };
        match self.kind {
            Preview::Markdown => window.dispatch_action(zoom_action(up), cx),
            _ => self.step(up, Some(e.position), cx),
        }
    }

    fn on_drag(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.dragged else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.dragged = None;
            return;
        }
        let by = from - e.position;
        self.dragged = Some(e.position);
        self.scroll_by(by.x.into(), by.y.into(), cx);
    }

    // ---- drawing -----------------------------------------------------------------------

    /// Page `i`, drawn as large as it is.
    fn draw_page(&mut self, i: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(&(w, h)) = self.about.pages.get(i) else {
            return div().into_any_element();
        };
        let unit = if self.kind == Preview::Pdf { POINT } else { 1. };
        let scale = self.scale() * unit;
        let (w, h) = ((w * scale).round().max(1.), (h * scale).round().max(1.));
        // Before the first drawing nobody knows how much room there is.
        if self.pane.width > px(0.) {
            self.want(i, (w * window.scale_factor()).round() as u32, cx);
        }
        let painted = self.painted.get(&i).map(|p| p.image.clone());
        let paper = self.kind == Preview::Pdf;
        div()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .when(paper, |d| d.bg(gpui::white()).shadow_md())
            .children(painted.map(|p| {
                img(p)
                    .id(("page", i))
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill)
            }))
            .into_any_element()
    }

    fn draw_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.kind {
            Preview::Markdown => list(
                self.list.clone(),
                cx.processor(|this, i, _, cx| markdown_view::draw(this, i, cx)),
            )
            .size_full()
            .into_any_element(),
            Preview::Pdf => {
                let widest = self.about.pages.iter().fold(1f32, |a, p| a.max(p.0));
                let wide = widest * POINT * self.scale() + 2. * MARGIN;
                let pages = list(
                    self.list.clone(),
                    cx.processor(|this, i, window: &mut Window, cx| {
                        div()
                            .flex()
                            .justify_center()
                            .w_full()
                            .pt(px(MARGIN))
                            .when(i + 1 == this.about.pages.len(), |d| d.pb(px(MARGIN)))
                            .child(this.draw_page(i, window, cx))
                            .into_any_element()
                    }),
                );
                div()
                    .id("strip")
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .child(pages.h_full().w_full().min_w(px(wide)))
                    .into_any_element()
            }
            Preview::Picture | Preview::Vector => div()
                .id("picture")
                .size_full()
                .overflow_scroll()
                .track_scroll(&self.scroll)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_w_full()
                        .min_h_full()
                        .w(px(self.about.pages.first().map_or(1., |p| p.0)
                            * self.scale()
                            + 2. * MARGIN))
                        .h(px(self.about.pages.first().map_or(1., |p| p.1)
                            * self.scale()
                            + 2. * MARGIN))
                        .child(self.draw_page(0, window, cx)),
                )
                .into_any_element(),
        }
    }

    /// Where in the strip this is.
    fn draw_thumb(&self) -> Option<AnyElement> {
        let t = self.theme;
        let most = f32::from(self.list.max_offset_for_scrollbar().y);
        let at = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        let high = f32::from(self.list.viewport_bounds().size.height);
        if !self.is_strip() || most < 1. || high < 1. {
            return None;
        }
        let long = (high * high / (high + most)).max(24.);
        let thumb = div()
            .absolute()
            .right(px(3.))
            .top(px((high - long) * (at / most).clamp(0., 1.)))
            .w(px(6.))
            .h(px(long))
            .rounded_full()
            .bg(t.thumb);
        Some(thumb.into_any_element())
    }

    /// What it is, and how large it is shown.
    fn draw_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let mut said = Vec::new();
        match (self.kind, self.about.pages.as_slice()) {
            (Preview::Pdf, pages) if !pages.is_empty() => {
                let at = self.list.logical_scroll_top().item_ix + 1;
                said.push(format!("Page {} of {}", at.min(pages.len()), pages.len()));
            }
            (Preview::Picture | Preview::Vector, [(w, h)]) => {
                said.push(format!("{} × {}", w.round(), h.round()));
            }
            _ => {}
        }
        if self.kind == Preview::Markdown {
            let name = self.path.strip_prefix(&self.root).unwrap_or(&self.path);
            said.push(name.display().to_string());
        } else if self.bytes > 0 {
            said.push(size(self.bytes));
        }
        let zooms = self.kind != Preview::Markdown && !self.about.pages.is_empty();
        let zoom = format!("{}%", (self.scale() * 100.).round());
        let path = self.path.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(t.size.head - 6.))
            .px_3()
            .border_b_1()
            .border_color(t.line)
            .text_size(px(t.size.small))
            .text_color(t.dim)
            .child(div().flex_1().min_w_0().truncate().child(said.join(", ")))
            .when(zooms, |d| {
                d.child(
                    icon_button("smaller", "minus", t)
                        .tooltip(tip("Smaller", "⌘-", t))
                        .on_click(cx.listener(|this, _, _, cx| this.step(false, None, cx))),
                )
                .child(
                    div()
                        .id("whole")
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(t.size.button))
                        .min_w(px(44.))
                        .rounded(px(5.))
                        .hover(|d| d.bg(t.hover))
                        .child(zoom)
                        .tooltip(tip("Fit into the pane, or show it at its size", "⌘0", t))
                        .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                )
                .child(
                    icon_button("larger", "plus", t)
                        .tooltip(tip("Larger", "⌘+", t))
                        .on_click(cx.listener(|this, _, _, cx| this.step(true, None, cx))),
                )
            })
            .when(self.kind.is_text(), |d| {
                d.child(
                    icon_button("text", "edit", t)
                        .debug_selector(|| "preview-text".into())
                        .tooltip(tip("Edit the text", "⇧⌘V", t))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Text))),
                )
            })
            .child(
                icon_button("outside", "zoom", t)
                    .tooltip(tip("Open in its usual program", "", t))
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            )
    }

    /// Fits it into the pane, or shows it at its own size if it does.
    fn reset(&mut self, cx: &mut Context<Self>) {
        let to = match self.zoom {
            None => Some(1.),
            Some(_) => None,
        };
        self.zoom_to(to, None, cx);
    }
}

fn size(bytes: usize) -> String {
    match bytes as f64 {
        b if b < 1024. => format!("{b} bytes"),
        b if b < 1024. * 1024. => format!("{:.0} KB", b / 1024.),
        b => format!("{:.1} MB", b / 1024. / 1024.),
    }
}

impl Render for PreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        for image in std::mem::take(&mut self.old) {
            cx.drop_image(image, Some(window));
        }
        self.wanted.clear();
        let there = !self.about.pages.is_empty() || !self.doc.blocks.is_empty();
        let body = match &self.error {
            Some(e) => {
                let path = self.path.clone();
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_color(t.dim)
                    .child(format!("It cannot be shown: {e}"))
                    .child(
                        button("outside-too", "Open in its usual program", false, t)
                            .on_click(move |_, _, cx| cx.open_with_system(&path)),
                    )
                    .into_any_element()
            }
            None if there => self.draw_body(window, cx),
            None if self.reading => div().into_any_element(),
            None => div()
                .p_4()
                .text_color(t.dim)
                .child("There is nothing in it yet.")
                .into_any_element(),
        };
        let this = cx.entity().downgrade();
        let wheel = this.clone();
        let zooms = self.kind != Preview::Markdown;
        div()
            .key_context("Preview")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .on_key_down(cx.listener(Self::on_key))
            .when(zooms, |d| {
                d.on_action(cx.listener(|this, _: &EditorZoomIn, _, cx| this.step(true, None, cx)))
                    .on_action(
                        cx.listener(|this, _: &EditorZoomOut, _, cx| this.step(false, None, cx)),
                    )
                    .on_action(cx.listener(|this, _: &EditorZoomReset, _, cx| this.reset(cx)))
            })
            .when(!self.bare, |d| d.child(self.draw_bar(cx)))
            .child(
                div()
                    .id("body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            this.dragged = zooms.then_some(e.position);
                        }),
                    )
                    .on_mouse_move(cx.listener(Self::on_drag))
                    .child(
                        canvas(
                            move |bounds: Bounds<Pixels>, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    if this.pane != bounds.size {
                                        let before = this.scale();
                                        this.pane = bounds.size;
                                        this.lay_out(this.scale() / before.max(1e-3));
                                        cx.notify();
                                    }
                                });
                            },
                            move |bounds, (), window, _| {
                                // Before what scrolls gets it.
                                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                                    if phase.capture() && bounds.contains(&e.position) {
                                        let _ = wheel.update(cx, |v, cx| v.on_wheel(e, window, cx));
                                    }
                                });
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(body)
                    .children(self.draw_thumb()),
            )
    }
}

impl Workspace {
    fn previews(&self) -> impl Iterator<Item = &Entity<PreviewView>> {
        self.items().filter_map(|i| match i {
            Item::Preview(p) => Some(p),
            _ => None,
        })
    }

    fn add_preview(
        &mut self,
        path: &Path,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PreviewView>> {
        let kind = Preview::of(path)?;
        let folder = path.parent().unwrap_or(path).to_path_buf();
        let root = self.index.places().of(path).map(|p| p.path.clone());
        let root = root.filter(|_| self.root.is_some());
        let (root, theme) = (root.unwrap_or(folder), self.theme);
        let view = cx.new(|cx| PreviewView::new(path.to_path_buf(), kind, root, theme, cx));
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            PreviewEvent::Text => this.edit_text_of(view, window, cx),
            PreviewEvent::Web(url) => cx.open_url(url),
            PreviewEvent::Open(path, heading) => {
                this.follow_link(view, path, heading, window, cx);
            }
        });
        self.subscriptions.push(events);
        self.add(Item::Preview(view.clone()), pane, window, cx);
        let text = self.text_of(path, cx);
        view.update(cx, |v, cx| v.load(text, cx));
        Some(view)
    }

    /// The preview that has the focus.
    fn preview(&self) -> Option<&Entity<PreviewView>> {
        match self.current()? {
            Item::Preview(p) => Some(p),
            _ => None,
        }
    }

    /// The file in front, as text or as what it is.
    pub fn file_in_front(&self, cx: &App) -> Option<PathBuf> {
        if let Some(p) = self.preview() {
            return Some(p.read(cx).path().to_path_buf());
        }
        self.editor()?.read(cx).path().cloned()
    }

    /// What an editor has of the file.
    fn text_of(&self, path: &Path, cx: &App) -> Option<String> {
        let is_it = |e: &&Entity<crate::editor_view::EditorView>| {
            e.read(cx).path().is_some_and(|p| p == path)
        };
        let editor = self.editors().find(is_it)?;
        Some(editor.read(cx).doc().text().to_string())
    }

    /// Shows a file in `pane` as what it is. Returns whether there is a way to.
    pub fn open_preview_in(
        &mut self,
        path: &Path,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.add_preview(path, pane, window, cx).is_some()
    }

    /// The tab that shows a file as what it is, if there is one.
    pub fn preview_of(&self, path: &Path, cx: &App) -> Option<Item> {
        let mut all = self.previews();
        let open = all.find(|p| p.read(cx).path() == path)?;
        Some(Item::Preview(open.clone()))
    }

    /// From the text to what it shows, beside it, and back.
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current().cloned() {
            Some(Item::Preview(p)) if p.read(cx).kind().is_text() => {
                self.edit_text_of(&p, window, cx);
            }
            Some(Item::Editor(e)) => {
                let (path, line) = (e.read(cx).path().cloned(), e.read(cx).place().0);
                let path = path.filter(|p| Preview::of(p).is_some());
                let Some(path) = path else {
                    return self.say("Only Markdown and SVG have a preview".into(), cx);
                };
                if let Some(open) = self.preview_of(&path, cx) {
                    self.show(&open, window, cx);
                } else {
                    let pane = self.pane_beside(window, cx);
                    self.add_preview(&path, pane, window, cx);
                }
                if let Some(Item::Preview(p)) = self.preview_of(&path, cx) {
                    p.update(cx, |p, cx| p.go(Go::Line(line), cx));
                }
            }
            _ => self.say("There is no text to preview here".into(), cx),
        }
    }

    fn edit_text_of(
        &mut self,
        view: &Entity<PreviewView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = view.read(cx).path().to_path_buf();
        self.open_text(&path, window, cx);
    }

    fn follow_link(
        &mut self,
        from: &Entity<PreviewView>,
        path: &Path,
        heading: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let heading = || Go::Heading(heading.to_string());
        if path == from.read(cx).path() {
            return from.update(cx, |p, cx| p.go(heading(), cx));
        }
        if path.is_dir() {
            return cx.reveal_path(path);
        }
        if !path.is_file() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return self.warn(format!("There is no {name}"), cx);
        }
        // From one text to the next, as in a browser.
        if Preview::of(path) != Some(Preview::Markdown) {
            return self.open_file(path, window, cx);
        }
        match self.preview_of(path, cx) {
            Some(open) => self.show(&open, window, cx),
            None => {
                let pane = self.pane_of(&Item::Preview(from.clone()));
                let pane = pane.unwrap_or(self.focused);
                self.add_preview(path, pane, window, cx);
            }
        }
        if let Some(Item::Preview(p)) = self.preview_of(path, cx) {
            p.update(cx, |p, cx| p.go(heading(), cx));
        }
    }

    /// Previews follow what is typed.
    pub fn preview_edits(&self, path: &Path, cx: &mut Context<Self>) {
        let showing = |p: &&Entity<PreviewView>| p.read(cx).path() == path;
        let all: Vec<_> = self.previews().filter(showing).cloned().collect();
        if all.is_empty() {
            return;
        }
        let text = self.text_of(path, cx);
        for p in all {
            p.update(cx, |p, cx| p.load(text.clone(), cx));
        }
    }

    /// A file changed on disk.
    pub fn preview_changes(&self, path: &Path, cx: &mut Context<Self>) {
        // What an editor has is newer, and it tells itself.
        let edited = self.text_of(path, cx).is_some();
        for p in self.previews().cloned().collect::<Vec<_>>() {
            if !edited || p.read(cx).path() != path {
                p.update(cx, |p, cx| p.changed(path, cx));
            }
        }
    }

    /// The pane to the right of this one, or a new one there.
    fn pane_beside(&mut self, _: &mut Window, _: &mut Context<Self>) -> PaneId {
        let from = self.main_pane();
        let all = hefest_core::Rect::new(0, 0, 1000, 1000);
        let right = hefest_core::model::layout::neighbor(
            &self.tree.rects(all),
            from,
            hefest_core::Dir::Right,
        );
        if let Some(id) = right.filter(|id| !self.only_agents(*id)) {
            return id;
        }
        let id = self.new_pane();
        self.tree.split(from, Axis::Horizontal, id);
        self.zoomed = false;
        id
    }
}
