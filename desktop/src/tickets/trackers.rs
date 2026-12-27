//! Connecting Jira and the others, and the menus.

use super::*;

impl Workspace {
    pub fn connect_tracker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_address("", window, cx);
    }

    fn ask_address(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<&str> = Service::ALL.iter().map(|s| s.label()).collect();
        let note = format!(
            "For {}: open the project there and copy the address, such as {}",
            names.join(", "),
            Service::Jira.example()
        );
        self.ask_text(
            "Address of the project in your tracker",
            text,
            0..text.len(),
            &note,
            |this, address, window, cx| match Connection::from_address(&address) {
                Ok(to) if to.wants_user() => this.ask_account(to, window, cx),
                Ok(to) => this.ask_token(to, window, cx),
                Err(e) => {
                    this.warn(e, cx);
                    this.ask_address(&address, window, cx);
                }
            },
            window,
            cx,
        );
    }

    fn ask_account(&mut self, to: Connection, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_text(
            format!("Your account at {}", to.url.trim_start_matches("https://")),
            "",
            0..0,
            "The email address you sign in with. Jira Cloud wants it beside the token.",
            move |this, user, window, cx| {
                let to = Connection { user, ..to.clone() };
                this.ask_token(to, window, cx);
            },
            window,
            cx,
        );
    }

    fn ask_token(&mut self, to: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let note = format!(
            "{}. It is kept on this computer and sent only to {}.",
            to.service.token(),
            to.url
        );
        self.ask_secret(
            format!("Token for {} in {}", to.project, to.service.label()),
            &note,
            move |this, token, _, cx| {
                let Some(desk) = this.tickets.desk.clone() else {
                    return this.warn("There is no home folder to keep it in".into(), cx);
                };
                let to = to.clone();
                this.say(format!("Asking {}…", to.service.label()), cx);
                this.job(
                    move || desk.connect(to, &token),
                    |this, name, window, cx| match name {
                        Ok(name) => {
                            this.say(format!("Connected {name}"), cx);
                            this.show_section(Section::Tasks, window, cx);
                            this.ask_again(None, cx);
                        }
                        Err(e) => this.warn(e, cx),
                    },
                    cx,
                );
            },
            window,
            cx,
        );
    }

    fn drop_tracker(&mut self, c: Arc<Connection>, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm(
            &format!("Disconnect {}?", c.name),
            &format!(
                "Nothing changes in {}. Its token is deleted from this computer.",
                c.service.label()
            ),
            "Disconnect",
            move |this, _, cx| {
                let Some(desk) = this.tickets.desk.clone() else {
                    return;
                };
                this.job(
                    move || desk.drop(&c),
                    |this, gone, _, cx| {
                        if let Err(e) = gone {
                            this.warn(e, cx);
                        }
                        this.ask_again(None, cx);
                    },
                    cx,
                );
            },
            window,
            cx,
        );
    }

    /// What the page of a ticket has no button for.
    pub fn more_choices(&self, at: &TicketAt) -> Vec<Choice> {
        let mut menu = Vec::new();
        if let Some(url) = at.ticket.url.clone() {
            menu.push(Choice::new("copy", "Copy its address", move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
            }));
        }
        let branch = at.ticket.branch();
        menu.push(Choice::new(
            "branch",
            "Copy a name for its branch",
            move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(branch.clone()));
            },
        ));
        if matches!(at.source, Source::Own(_)) {
            let shown = at.clone();
            menu.push(Choice::new(
                "file",
                "Open its file",
                move |w, window, cx| {
                    w.show_source(&shown, window, cx);
                },
            ));
            let at = at.clone();
            menu.push(Choice::new("trash", "Delete…", move |w, window, cx| {
                w.remove_ticket(&at, window, cx);
            }));
        }
        menu
    }

    pub fn ticket_menu(&self, at: &TicketAt) -> Vec<Choice> {
        let mut menu = self.start_choices(at);
        let edited = at.clone();
        menu.push(Choice::new("edit", "Edit", move |w, window, cx| {
            w.edit_ticket(edited.clone(), window, cx);
        }));
        if let Source::Tracker(c) = &at.source {
            let (shown, title) = (at.clone(), format!("Open in {}", c.service.label()));
            menu.push(Choice::new("globe", title, move |w, window, cx| {
                w.show_source(&shown, window, cx);
            }));
        }
        menu.extend(self.more_choices(at));
        menu
    }

    pub fn source_menu(&self, source: &Source) -> Vec<Choice> {
        let (new, again) = (source.clone(), source.clone());
        let mut menu = vec![
            Choice::new("plus", "New task…", move |w, window, cx| {
                w.new_ticket(Some(new.clone()), window, cx);
            }),
            Choice::new("refresh", "Read again", move |w, _, cx| {
                w.ask_again(Some(&again), cx);
            }),
        ];
        if let Source::Tracker(c) = source {
            let c = c.clone();
            menu.push(Choice::new(
                "close",
                "Disconnect…",
                move |w, window, cx| {
                    w.drop_tracker(c.clone(), window, cx);
                },
            ));
        }
        menu
    }
}
