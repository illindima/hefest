//! A web page in a pane, drawn by the browser the system has built in: WebKit on macOS, WebView2
//! on Windows.
//!
//! On macOS GPUI draws over it, so menus and boxes lie on top as they do everywhere. On Windows
//! it is a window of its own over what GPUI draws: it is placed after every frame, and hidden
//! while something lies over it ([`Page::settle`]).
//!
//! The page gets what [`Site`] gives it. It may not ask for the camera, save files or open
//! windows, it leaves nothing behind, and nothing it does reaches the app but [`Said`].

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Action, AnyElement, App, Bounds, FocusHandle, Focusable, NativeView, Pixels, Window, canvas,
    prelude::*,
};
use hefest_preview::Site;
use wry::http::Response;
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionResponse, Rect, WebView, WebViewBuilder, dpi,
};

const SCHEME: &str = "hefest";
/// A page that opens one link after the other does it on its own.
const BETWEEN: Duration = Duration::from_millis(800);

/// Links to the web are asked for like windows, which only a click may do. Left to itself the
/// page would go there, in the pane.
const LINKS: &str = r#"addEventListener("click", e => {
  const a = e.composedPath().find(n => n.localName === "a" && n.href);
  if (!a || e.defaultPrevented || !/^(https?|mailto):/.test(a.href)) return;
  if (a.origin === location.origin) return;
  e.preventDefault();
  open(a.href, "_blank");
});"#;

/// What happened in a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// This is shown now, as in [`Site::answer`].
    At(String),
    /// A link to the web was clicked.
    Web(String),
}

/// Over everything the app draws, and where it is.
#[derive(Default)]
struct Over {
    /// Where the last frame drew it, until [`Page::settle`].
    drawn: Cell<Option<Bounds<Pixels>>>,
    placed: Cell<Option<Bounds<Pixels>>>,
}

enum Place {
    Under(NativeView),
    Over(Rc<Over>),
}

pub struct Page {
    // Before the view: this takes it out of the window.
    place: Place,
    view: WebView,
}

fn home() -> String {
    match cfg!(windows) {
        true => format!("http://{SCHEME}.page"),
        false => format!("{SCHEME}://page"),
    }
}

/// The address within the site, if it is one of it.
fn within(url: &str) -> Option<&str> {
    let rest = url.strip_prefix(&home())?;
    (rest.is_empty() || rest.starts_with('/')).then_some(rest)
}

fn is_web(url: &str) -> bool {
    let starts = |s: &&str| {
        url.get(..s.len())
            .is_some_and(|u| u.eq_ignore_ascii_case(s))
    };
    within(url).is_none() && ["http://", "https://", "mailto:"].iter().any(starts)
}

/// Whether a page or a frame in it may go there.
fn may_go(url: &str, free: bool) -> bool {
    let blank = ["about:blank", "about:srcdoc"].contains(&url);
    // Of a page that may do what it likes, frames may show other places.
    blank || within(url).is_some() || (free && is_web(url) && !url.starts_with("mailto:"))
}

impl Page {
    /// Shows the page of `site`. `tell` is called from within the system, at any time: it may
    /// only pass on what it hears.
    /// `over`: the way it is on Windows, which can be tried on a Mac.
    pub fn new(
        site: Arc<Site>,
        over: bool,
        tell: impl Fn(Said) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self, String> {
        let free = site.is_free();
        let loaded = Rc::new(tell);
        let asked = loaded.clone();
        let last = Cell::new(None::<Instant>);
        let start = format!("{}{}", home(), site.address());
        let mut build = WebViewBuilder::new()
            .with_incognito(true)
            // Until a frame has said where. Under what GPUI draws, GPUI hides it.
            .with_visible(!over)
            .with_focused(false)
            .with_devtools(false)
            .with_clipboard(false)
            .with_autoplay(false)
            .with_hotkeys_zoom(false)
            .with_general_autofill_enabled(false)
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_navigation_handler(move |url| may_go(&url, free))
            .with_new_window_req_handler(move |url, _| {
                let soon = last.get().is_some_and(|l| l.elapsed() < BETWEEN);
                if free && is_web(&url) && !soon {
                    last.set(Some(Instant::now()));
                    asked(Said::Web(url));
                }
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, PageLoadEvent::Finished) {
                    let at = within(&url).unwrap_or(&url).to_string();
                    loaded(Said::At(at));
                }
            })
            .with_asynchronous_custom_protocol(SCHEME.into(), move |_, asks, responder| {
                let site = site.clone();
                // Reading may take a while, and this is the thread that draws.
                std::thread::spawn(move || responder.respond(answer(&site, asks.uri().path())));
            })
            .with_url(start);
        build = match free {
            true => build.with_initialization_script(LINKS),
            false => build.with_javascript_disabled(),
        };
        let view = build.build_as_child(window).map_err(|e| e.to_string())?;
        let place = match over {
            true => Place::Over(Rc::default()),
            false => Place::Under(under(&view, window, cx)?),
        };
        Ok(Self { place, view })
    }

    /// The page again, with what changed in its files.
    pub fn reload(&self) {
        let _ = self.view.reload();
    }

    /// Back to the page of the site that was shown first.
    pub fn go_home(&self, site: &Site) {
        let _ = self.view.load_url(&format!("{}{}", home(), site.address()));
    }

    pub fn zoom(&self, by: f32) {
        let _ = self.view.zoom(by.into());
    }

    /// Calls `then` with what is selected, from another thread.
    pub fn selected(&self, then: impl Fn(String) + Send + 'static) {
        let asked = self
            .view
            .evaluate_script_with_callback("String(getSelection())", then);
        // No page, nothing selected.
        drop(asked);
    }

    /// Who has the keys while they go to the page, where GPUI knows.
    pub fn focus(&self, cx: &App) -> Option<FocusHandle> {
        match &self.place {
            Place::Under(view) => Some(view.focus_handle(cx)),
            Place::Over(_) => None,
        }
    }

    /// The keys of this action are the app's, whatever the page does with keys.
    pub fn keep<A: Action>(&self) {
        if let Place::Under(view) = &self.place {
            view.reserve_action::<A>();
        }
    }

    /// The page, as large as what it is put into.
    pub fn draw(&self) -> AnyElement {
        match &self.place {
            Place::Under(view) => view.clone().into_any_element(),
            Place::Over(over) => {
                let over = over.clone();
                let mark = move |bounds, (), _: &mut Window, _: &mut App| {
                    over.drawn.set(Some(bounds));
                };
                canvas(|_, _, _| {}, mark).size_full().into_any_element()
            }
        }
    }

    /// After a frame: puts the page where it was drawn, or hides it if it was not, or if
    /// something is `covered` by it.
    pub fn settle(&self, covered: bool) {
        let Place::Over(over) = &self.place else {
            return;
        };
        let to = over.drawn.take().filter(|_| !covered);
        if over.placed.replace(to) == to {
            return;
        }
        if let Some(b) = to {
            let (at, size) = (b.origin, b.size);
            let bounds = Rect {
                position: dpi::LogicalPosition::new(f32::from(at.x), f32::from(at.y)).into(),
                size: dpi::LogicalSize::new(f32::from(size.width), f32::from(size.height)).into(),
            };
            let _ = self.view.set_bounds(bounds);
        }
        let _ = self.view.set_visible(to.is_some());
        if to.is_none() {
            let _ = self.view.focus_parent();
        }
    }
}

#[cfg(target_os = "macos")]
fn under(view: &WebView, window: &mut Window, cx: &mut App) -> Result<NativeView, String> {
    use wry::WebViewExtMacOS;
    let view = view.webview();
    // The library put it into the window itself.
    view.removeFromSuperview();
    let at = std::ptr::NonNull::from(&*view).cast();
    // SAFETY: it is an `NSView`, alive (`Page` has it longer than what this returns) and in no
    // other view since the line above. `Page` leaves its place to GPUI from here on.
    #[expect(unsafe_code)]
    let made = unsafe { NativeView::new(at, window, cx) };
    let made = made.map_err(|e| e.to_string())?;
    // What a browser has behind a page that says nothing about it.
    made.set_background(gpui::white(), cx);
    Ok(made)
}

#[cfg(not(target_os = "macos"))]
fn under(_: &WebView, _: &mut Window, _: &mut App) -> Result<NativeView, String> {
    Err("GPUI draws over views of the system on macOS only".into())
}

fn answer(site: &Site, path: &str) -> Response<Cow<'static, [u8]>> {
    let got = site.answer(path);
    let status = if got.found { 200 } else { 404 };
    let mut made = Response::builder()
        .status(status)
        .header("Content-Type", got.kind)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff");
    if let Some(policy) = got.policy {
        made = made.header("Content-Security-Policy", policy);
    }
    made.body(Cow::from(got.body)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_stays_where_it_may_be() {
        let own = format!("{}/shop/a.html", home());
        assert_eq!(within(&own), Some("/shop/a.html"));
        for free in [true, false] {
            assert!(may_go(&own, free) && may_go("about:blank", free));
            for no in [
                "file:///etc/passwd",
                "javascript:1",
                "mailto:a@b.c",
                "ssh://a",
            ] {
                assert!(!may_go(no, free), "{no}");
            }
        }
        // It begins like its own address, and is another.
        let like = format!("{}.evil.com/", home());
        assert_eq!(within(&like), None);
        assert!(!may_go(&like, false));
        assert!(may_go("https://example.com", true) && !may_go("https://example.com", false));
        assert!(is_web("HTTPS://example.com") && !is_web(&own));
    }
}
