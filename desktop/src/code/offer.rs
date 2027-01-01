//! What is missing for the open files, such as a language's server: a card at the bottom right
//! says so, with the command that installs it. It stays until it is answered.

use gpui::{ClipboardItem, Context, FontWeight, Window, div, prelude::*, px};
use hefest_core::model::offer::{Does, Offer};
use hefest_core::model::task::Task;
use hefest_sys::offers;

use crate::base::sizes::ROUND;
use crate::base::ui::{button, icon, icon_button, popup, tip};
use crate::workspace::Workspace;

const WIDE: f32 = 380.;
/// How far it is from the edges of the panes it is over.
const AWAY: f32 = 14.;

impl Workspace {
    /// Offers something, unless the user said once that it need not be.
    pub fn offer(&mut self, offer: Offer, cx: &mut Context<Self>) {
        let file = self.paths.as_ref().map(|p| offers::file(&p.data_dir));
        let no = |what: &String| file.as_ref().is_some_and(|f| offers::declined(f, what));
        if !offer.what.iter().any(no) {
            self.lsp.offers.add(offer);
            cx.notify();
        }
    }

    /// Runs it in a terminal, where the user sees what it does and can answer it.
    pub fn install(&mut self, task: Task, window: &mut Window, cx: &mut Context<Self>) {
        self.await_installs(cx);
        let folder = task.folder.as_ref();
        // Only what is done to an open project needs its files to be saved.
        if folder.is_some_and(|f| self.index.places().of(f).is_some()) {
            self.run_task(task, window, cx);
        } else {
            self.start_task(task, window, cx);
        }
    }

    fn take_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offer) = self.lsp.offers.answered() else {
            return;
        };
        match offer.does() {
            Does::Run(task) => self.install(task, window, cx),
            Does::Copy(command) => {
                cx.write_to_clipboard(ClipboardItem::new_string(command));
                self.await_installs(cx);
                self.say("Copied".into(), cx);
            }
            Does::Open(page) => {
                self.await_installs(cx);
                cx.open_url(&page);
            }
        }
        cx.notify();
    }

    fn decline_offer(&mut self, for_good: bool, cx: &mut Context<Self>) {
        let offer = self.lsp.offers.answered();
        cx.notify();
        let Some(offer) = offer.filter(|_| for_good) else {
            return;
        };
        let file = self.paths.as_ref().map(|p| offers::file(&p.data_dir));
        let kept = file.map_or(Ok(()), |f| offers::decline(&f, &offer.what));
        match kept {
            Ok(()) => self.say("Not offered again. The commands still have it".into(), cx),
            Err(e) => self.warn(format!("Only until this window closes: {e}"), cx),
        }
    }

    pub fn draw_offer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (t, all) = (self.theme, &self.lsp.offers);
        let offer = all.front()?;
        let (view, panes) = (window.viewport_size(), self.area.bottom_right());
        let more = all.len() - 1;
        let close = icon_button("offer-close", "close", t)
            .debug_selector(|| "offer-close".into())
            .tooltip(tip("Not now", "", t))
            .on_click(cx.listener(|this, _, _, cx| this.decline_offer(false, cx)));
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("plug", t.accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(offer.title()),
            )
            .child(close);
        let command = div()
            .px_2()
            .py_1p5()
            .rounded(px(ROUND))
            .bg(t.active)
            .font_family(t.size.mono)
            .text_size(px(t.size.small))
            .child(offer.line().to_string());
        let yes = offer.does().label();
        let answers = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                button("offer-yes", yes, true, t)
                    .debug_selector(|| "offer-yes".into())
                    .on_click(cx.listener(|this, _, window, cx| this.take_offer(window, cx))),
            )
            .child(
                button("offer-never", "Don’t ask again", false, t)
                    .debug_selector(|| "offer-never".into())
                    .on_click(cx.listener(|this, _, _, cx| this.decline_offer(true, cx))),
            )
            .when(more > 0, |d| {
                let more = div()
                    .text_size(px(t.size.small))
                    .text_color(t.dim)
                    .child(format!("{more} more"));
                d.child(div().flex_1()).child(more)
            });
        Some(
            popup(t)
                .id("offer")
                .debug_selector(|| "offer".into())
                .absolute()
                .right((view.width - panes.x).max(px(0.)) + px(AWAY))
                .bottom((view.height - panes.y).max(px(0.)) + px(AWAY))
                .w(px(WIDE))
                .flex()
                .flex_col()
                .gap_2p5()
                .p_3()
                .child(head)
                .child(div().text_color(t.dim).child(offer.text.clone()))
                .child(command)
                .child(answers),
        )
    }
}
