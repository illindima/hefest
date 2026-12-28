//! Who last changed a line: a few words beside the cursor's line, and more over them, with what
//! the commit did to the line.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, Bounds, ClipboardItem, Context, Pixels, Point, SharedString, Window,
    anchored, deferred, div, point, prelude::*, px,
};
use hefest_core::model::git::{BlameLine, LineStory};

use crate::base::ui::{button, icon_label, popup, tip, tool_button};
use crate::views::editor::{EditorEvent, EditorView};

const REST: Duration = Duration::from_millis(300);
const AWAY: Duration = Duration::from_millis(250);
const WIDE: f32 = 640.;

/// What is shown over a line's note.
pub struct Told {
    pub of: BlameLine,
    /// It comes a moment later than what is known already.
    pub story: Option<Result<Arc<LineStory>, String>>,
    /// Around the note.
    at: Bounds<Pixels>,
    by_key: bool,
    /// The pointer is on it.
    inside: bool,
}

fn age(b: &BlameLine) -> String {
    b.age(hefest_sys::now())
}

impl EditorView {
    /// The pointer came to a note, or left it.
    pub fn point_at_note(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let on = |(at, _): &&(Bounds<Pixels>, usize)| p.is_some_and(|p| at.contains(&p));
        let over = self.notes.iter().find(on).copied();
        if self.over_note.map(|n| n.1) == over.map(|n| n.1) {
            return;
        }
        self.over_note = over;
        let timer = cx.background_executor().timer(match over {
            Some(_) => REST,
            None => AWAY,
        });
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |v, cx| {
                if v.over_note.map(|n| n.1) != over.map(|n| n.1) {
                    return;
                }
                match over {
                    Some((at, line)) => v.tell_about(line, at, false, cx),
                    None => v.forget_story(cx),
                }
            });
        })
        .detach();
    }

    /// The pointer is neither on the note nor on what is said about it.
    fn forget_story(&mut self, cx: &mut Context<Self>) {
        let stays = |t: &Told| t.by_key || t.inside;
        if self.told.as_ref().is_some_and(|t| !stays(t)) {
            self.told = None;
            cx.notify();
        }
    }

    /// Tells about the cursor's line, asked for with a key.
    pub fn tell_about_line(&mut self, cx: &mut Context<Self>) {
        let line = self.place().0;
        let note = self.notes.iter().find(|n| n.1 == line).map(|n| n.0);
        let size = gpui::size(px(1.), px(self.theme.size.code_row));
        let below = Bounds::new(self.below_caret() - point(px(0.), size.height), size);
        self.tell_about(line, note.unwrap_or(below), true, cx);
    }

    fn tell_about(
        &mut self,
        line: usize,
        at: Bounds<Pixels>,
        by_key: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(of) = self.blame.as_ref().and_then(|b| b.get(line)).cloned() else {
            let text = "Git knows nothing about this line yet".to_string();
            return cx.emit(EditorEvent::Message(text));
        };
        self.assist.close();
        if !of.uncommitted {
            cx.emit(EditorEvent::Story(of.clone()));
        }
        self.told = Some(Told {
            of,
            story: None,
            at,
            by_key,
            inside: false,
        });
        cx.notify();
    }

    /// Git's answer, if it is still wanted.
    pub fn story(
        &mut self,
        of: &BlameLine,
        story: Result<LineStory, String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(told) = self.told.as_mut().filter(|t| t.of == *of) {
            told.story = Some(story.map(Arc::new));
            cx.notify();
        }
    }

    pub fn draw_story(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, told) = (self.theme, self.told.as_ref()?);
        let of = &told.of;
        let story = told.story.as_ref().and_then(|s| s.as_ref().ok());
        let small = |text: String| {
            div()
                .text_size(px(t.size.small))
                .text_color(t.dim)
                .child(SharedString::from(text))
        };
        let when = match story {
            _ if of.uncommitted => "Not committed yet".to_string(),
            Some(s) => format!("{}, {}", age(of), s.date),
            None => age(of),
        };
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(of.author.clone()),
            )
            .child(small(when));
        let message = story.map_or(of.summary.as_str(), |s| s.message.as_str());
        let (title, more) = message.split_once('\n').unwrap_or((message, ""));
        let more = more.trim().to_string();
        let message = (!of.uncommitted).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().child(title.to_string()))
                .when(!more.is_empty(), |d| {
                    d.child(div().text_color(t.dim).child(SharedString::from(more)))
                })
        });
        let failed = told.story.as_ref().and_then(|s| s.as_ref().err());
        let failed = failed.map(|e| div().text_color(t.removed).child(e.clone()));
        let change = story.filter(|s| !s.change.is_empty()).map(|s| {
            let line = |(sign, text): &(char, String)| {
                let color = match sign {
                    '+' => Some(t.added),
                    '-' => Some(t.removed),
                    _ => None,
                };
                div()
                    .flex()
                    .px_2()
                    .when_some(color, |d, c| d.bg(c.opacity(0.13)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(16.))
                            .text_color(color.unwrap_or(t.faint))
                            .child(sign.to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(text.replace('\t', "    "))),
                    )
            };
            div()
                .py_1()
                .rounded_md()
                .overflow_hidden()
                .bg(t.plate)
                .border_1()
                .border_color(t.line)
                .font_family(t.size.mono)
                .text_size(px(t.size.text))
                .children(s.change.iter().map(line))
        });
        let count = |n: usize, what: &str| match n {
            1 => format!("1 {what}"),
            n => format!("{n} {what}s"),
        };
        let sums = story.map(|s| {
            div()
                .flex()
                .gap_2()
                .text_size(px(t.size.small))
                .text_color(t.dim)
                .child(count(s.files, "file"))
                .child(div().text_color(t.added).child(format!("+{}", s.added)))
                .child(div().text_color(t.removed).child(format!("−{}", s.removed)))
        });
        let (oid, whole) = (of.oid.to_string(), of.oid.to_string());
        let foot = (!of.uncommitted).then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_family(t.size.mono)
                        .text_size(px(t.size.small))
                        .text_color(t.steel)
                        .child(of.short.clone()),
                )
                .child(
                    tool_button("copy-commit", "copy", t)
                        .tooltip(tip("Copy the commit's id", "", t))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(whole.clone()));
                            cx.emit(EditorEvent::Message("Copied the commit's id".into()));
                        })),
                )
                .children(sums)
                .child(div().flex_1())
                .child(
                    button(
                        "every-line",
                        if self.who {
                            "Hide column"
                        } else {
                            "Every line"
                        },
                        false,
                        t,
                    )
                    .tooltip(tip("Who wrote each line, beside the numbers", "", t))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.told = None;
                        cx.emit(EditorEvent::WhoWrote);
                    })),
                )
                .child(
                    icon_label("open-commit", "commit", "Open commit", t)
                        .debug_selector(|| "open-commit".into())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.told = None;
                            cx.emit(EditorEvent::Commit(oid.clone()));
                        })),
                )
        });
        let what = popup(t)
            .id("story")
            .debug_selector(|| "story".into())
            .w(px(WIDE))
            .max_h(px(460.))
            .overflow_y_scroll()
            .cursor_default()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(t.size.text))
            .on_hover(cx.listener(|v, on: &bool, _, cx| {
                if let Some(told) = &mut v.told {
                    told.inside = *on;
                    told.by_key &= *on;
                }
                if !on {
                    v.over_note = None;
                    let timer = cx.background_executor().timer(AWAY);
                    cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |v, cx| {
                            if v.over_note.is_none() {
                                v.forget_story(cx);
                            }
                        });
                    })
                    .detach();
                }
            }))
            .child(head)
            .children(message)
            .children(failed)
            .children(change)
            .children(foot);
        let below = told.at.bottom() < window.viewport_size().height / 2.;
        let (y, anchor) = if below {
            (told.at.bottom() + px(2.), Anchor::TopLeft)
        } else {
            (told.at.top() - px(2.), Anchor::BottomLeft)
        };
        let place = anchored()
            .position(point(told.at.left() - px(12.), y))
            .anchor(anchor)
            .snap_to_window_with_margin(px(8.));
        Some(
            deferred(place.child(what))
                .with_priority(1)
                .into_any_element(),
        )
    }
}
