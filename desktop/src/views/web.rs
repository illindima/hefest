//! A web page as a browser shows it, in a tab: the part of a preview that is about it. The
//! browser is in `hefest-web`, and what a page may have in `hefest_preview::Site`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, ClipboardItem, Context, FocusHandle, Subscription, Window, div, prelude::*, px,
};
use hefest_core::model::preview::Preview;
use hefest_preview::Site;
use hefest_web::{Page, Said};

use crate::base::actions::*;
use crate::base::ui::{button, tip, tool_button};
use crate::views::preview::{PreviewEvent, PreviewView};

/// How long nobody types before the page follows.
const PAUSE: Duration = Duration::from_millis(250);

/// The page lies over the app, as it does on Windows: to try that on a Mac.
fn lies_over() -> bool {
    cfg!(not(target_os = "macos"))
        || (cfg!(feature = "drive") && std::env::var_os("HEFEST_WEB_OVER").is_some())
}

pub struct Web {
    site: Arc<Site>,
    page: Option<Page>,
    /// It was asked for, and comes after the frame.
    coming: bool,
    /// What it shows, if that is another page than its own.
    elsewhere: Option<String>,
    /// Which change is the latest.
    turn: usize,
    /// The folder can be trusted, if it is not yet.
    asks: bool,
    focused: Option<Subscription>,
}

impl Web {
    pub fn is_free(&self) -> bool {
        self.site.is_free()
    }

    /// What is typed and not saved yet.
    pub fn written(&self) -> Option<String> {
        self.site.written()
    }
}

impl PreviewView {
    /// A page of a folder that is trusted does what it does in a browser. `asks`: the folder is
    /// one the app knows, and can be trusted.
    pub fn open_web(&mut self, free: bool, asks: bool, cx: &mut Context<Self>) {
        let same = self.web.as_ref().is_some_and(|w| w.is_free() == free);
        if self.kind() != Preview::Html || same {
            return;
        }
        let site = Site::new(self.path(), self.root(), free);
        site.write(self.web.take().and_then(|w| w.written()));
        self.web = Some(Web {
            site: Arc::new(site),
            page: None,
            coming: false,
            elsewhere: None,
            turn: 0,
            asks: asks && !free,
            focused: None,
        });
        cx.notify();
    }

    /// Not while a frame is drawn: the system tells the app about it at once.
    fn make_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(web) = self.web.as_mut().filter(|w| w.page.is_none()) else {
            return;
        };
        if cfg!(test) {
            return;
        }
        let (tell, mut hears) = mpsc::unbounded();
        let tell = move |said| _ = tell.unbounded_send(said);
        let page = match Page::new(web.site.clone(), lies_over(), tell, window, cx) {
            Ok(page) => page,
            Err(e) => return self.fail(e, cx),
        };
        // What one leaves a page with.
        page.keep::<CommandPalette>();
        page.keep::<SearchEverywhere>();
        page.keep::<TogglePreview>();
        page.keep::<ToggleTerminal>();
        page.keep::<CloseTab>();
        page.keep::<NextTab>();
        page.keep::<PreviousTab>();
        page.zoom(self.zoom.unwrap_or(1.));
        if let Some(focus) = page.focus(cx) {
            if self.focus.is_focused(window) {
                window.focus(&focus, cx);
            }
            let hears = |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                cx.emit(PreviewEvent::Focused);
            };
            web.focused = Some(cx.on_focus(&focus, window, hears));
        }
        web.page = Some(page);
        cx.spawn(async move |this, cx| {
            while let Some(said) = hears.next().await {
                let heard = this.update(cx, |this, cx| match said {
                    Said::Web(url) => cx.emit(PreviewEvent::Web(url)),
                    Said::At(at) => {
                        let Some(web) = &mut this.web else { return };
                        web.elsewhere = Some(at).filter(|at| *at != web.site.address());
                        cx.notify();
                    }
                });
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The page follows what is typed, or what is in the file again.
    pub fn load_web(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        if let Some(web) = &self.web {
            web.site.write(text);
            self.reload_soon(cx);
        }
    }

    /// A file changed: the page may show it.
    pub fn web_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.web.as_ref().is_some_and(|w| w.site.uses(path)) {
            self.reload_soon(cx);
        }
    }

    fn reload_soon(&mut self, cx: &mut Context<Self>) {
        let Some(web) = &mut self.web else { return };
        web.turn += 1;
        let turn = web.turn;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, _| {
                let web = this.web.as_ref().filter(|w| w.turn == turn);
                if let Some(page) = web.and_then(|w| w.page.as_ref()) {
                    page.reload();
                }
            });
        })
        .detach();
    }

    pub fn zoom_web(&self) {
        if let Some(page) = self.web.as_ref().and_then(|w| w.page.as_ref()) {
            page.zoom(self.scale());
        }
    }

    pub fn web_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.web.as_ref()?.page.as_ref()?.focus(cx)
    }

    /// After a frame, for a page that lies over the app.
    pub fn settle(&self, covered: bool) {
        if let Some(page) = self.web.as_ref().and_then(|w| w.page.as_ref()) {
            page.settle(covered);
        }
    }

    /// What is selected on the page, to the clipboard.
    pub fn copy_web(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.web.as_ref().and_then(|w| w.page.as_ref()) else {
            return cx.propagate();
        };
        let (tell, mut hears) = mpsc::unbounded();
        page.selected(move |text| _ = tell.unbounded_send(text));
        cx.spawn(async move |_, cx| {
            let text = hears.next().await?;
            let text: String = serde_json::from_str(&text).ok()?;
            if !text.is_empty() {
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
            }
            Some(())
        })
        .detach();
    }

    pub fn draw_web(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(web) = &mut self.web else {
            return div().into_any_element();
        };
        if let Some(page) = &web.page {
            return page.draw();
        }
        if !std::mem::replace(&mut web.coming, true) {
            cx.defer_in(window, Self::make_page);
        }
        div().size_full().bg(gpui::white()).into_any_element()
    }

    /// Where the page is, and what it may not do.
    pub fn web_says(&self) -> String {
        let Some(web) = &self.web else {
            return String::new();
        };
        let own = self.path().strip_prefix(self.root());
        let own = own.unwrap_or(self.path()).display().to_string();
        let at = web.elsewhere.as_ref();
        at.map_or(own, |at| at.trim_start_matches('/').to_string())
    }

    pub fn web_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let Some(web) = &self.web else {
            return Vec::new();
        };
        let mut all = Vec::new();
        if !web.is_free() {
            let note = div()
                .id("tame")
                .flex_none()
                .text_color(t.dim)
                .child("Scripts are off")
                .tooltip(tip(
                    "This folder is not trusted: the page runs no scripts and loads nothing from the web",
                    "",
                    t,
                ));
            all.push(note.into_any_element());
        }
        if web.asks {
            let trust = button("trust", "Trust folder…", false, t)
                .debug_selector(|| "preview-trust".into())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Trust)));
            all.push(trust.into_any_element());
        }
        if web.elsewhere.is_some() {
            let back = tool_button("home", "left", t)
                .tooltip(tip("Back to this file", "", t))
                .on_click(cx.listener(|this, _, _, _| {
                    if let Some(web) = &this.web
                        && let Some(page) = &web.page
                    {
                        page.go_home(&web.site);
                    }
                }));
            all.push(back.into_any_element());
        }
        let again = tool_button("again", "refresh", t)
            .tooltip(tip("Load it again", "", t))
            .on_click(cx.listener(|this, _, _, cx| this.reload_soon(cx)));
        all.push(again.ml(px(4.)).into_any_element());
        all
    }
}
