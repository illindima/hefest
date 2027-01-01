//! What is missing for the open files, such as a language's server: a box at the bottom right
//! offers the command that installs it.

use hefest_core::model::offer::{Does, Offer};
use hefest_sys::offers;
use hefest_tui_state::{Action, OfferAnswer, StatusLevel};

use super::App;

impl App {
    /// Offers something, unless the user said once that it need not be.
    pub(super) fn offer_install(&mut self, offer: Offer) {
        let file = self.offers_file.as_ref();
        let no = |what: &String| file.is_some_and(|f| offers::declined(f, what));
        if !offer.what.iter().any(no) {
            self.state.offers.add(offer);
        }
    }

    pub(super) fn answer_offer(&mut self, answer: OfferAnswer) {
        let Some(offer) = self.state.offers.answered() else {
            self.set_status("Nothing is missing here", StatusLevel::Info);
            return;
        };
        match answer {
            OfferAnswer::NotNow => {}
            OfferAnswer::Never => self.never_offer(&offer),
            OfferAnswer::Install => {
                self.lsp.installs.wait();
                self.take_offer(offer.does());
            }
        }
    }

    fn take_offer(&mut self, does: Does) {
        match does {
            // Only what is done to an open project needs its files to be saved.
            Does::Run(task) => match task.folder.as_ref().map(|f| self.index.places().of(f)) {
                Some(Some(_)) => self.start_task(task),
                _ => self.dispatch(Action::RunTask(task)),
            },
            Does::Copy(text) => {
                let yank = hefest_editor::Yank {
                    text,
                    linewise: false,
                };
                self.clipboard.0.borrow_mut().set(yank);
                self.set_status("Copied", StatusLevel::Info);
            }
            Does::Open(page) => {
                if let Err(e) = hefest_sys::outside::open(page.as_ref()) {
                    self.set_status(format!("Could not open {page}: {e}"), StatusLevel::Warn);
                }
            }
        }
    }

    fn never_offer(&mut self, offer: &Offer) {
        let file = self.offers_file.as_ref();
        match file.map_or(Ok(()), |f| offers::decline(f, &offer.what)) {
            Ok(()) => self.set_status("Not offered again", StatusLevel::Info),
            Err(e) => {
                let text = format!("Only until Hefest closes: {e}");
                self.set_status(text, StatusLevel::Warn);
            }
        }
    }
}
