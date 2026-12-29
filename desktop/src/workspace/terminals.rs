//! Shells: in the dock, in panes, in the folder one asks for.

use super::*;

impl Workspace {
    pub fn home(&self) -> PathBuf {
        let root = self.root.clone().or_else(std::env::home_dir);
        root.unwrap_or_else(|| "/".into())
    }

    /// A terminal running what `spawn` says, in `pane`.
    pub fn add_terminal(
        &mut self,
        spawn: hefest_term::Spawn,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        let theme = self.theme;
        let term = cx.new(|cx| TerminalView::new(spawn, theme, cx));
        let events = cx.subscribe_in(&term, window, |this, term, event, window, cx| {
            let agent = this.agents.of(term).is_some();
            match event {
                TerminalEvent::Title => cx.notify(),
                TerminalEvent::Said(what) => this.warn(what.clone(), cx),
                TerminalEvent::Copied => this.say("A terminal changed the clipboard".into(), cx),
                TerminalEvent::Closed if !agent => {
                    this.remove(&Item::Terminal(term.clone()), window, cx);
                }
                _ if agent => this.on_agent_terminal(term, event, window, cx),
                _ => {}
            }
        });
        self.subscriptions.push(events);
        self.add(Item::Terminal(term.clone()), pane, window, cx);
        term
    }

    pub fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_in(DOCK, window, cx);
    }

    pub fn terminal_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_in(self.focused, window, cx);
    }

    fn new_terminal_in(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.folder_here(cx).unwrap_or_else(|| self.home());
        self.shell_in(folder, pane, window, cx);
    }

    pub fn terminal_at(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_in(pane, window, cx);
    }

    pub fn terminal_in(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.shell_in(folder, DOCK, window, cx);
    }

    fn shell_in(
        &mut self,
        folder: PathBuf,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shells = hefest_sys::shells::shell_profiles();
        let wanted = hefest_sys::shells::find_profile(&shells, &self.config.terminal.shell);
        let spawn = terminal::shell(wanted, folder);
        self.add_terminal(spawn, pane, window, cx);
    }

    pub fn choose_shell(&mut self, _: &ChooseShell, window: &mut Window, cx: &mut Context<Self>) {
        let choices = hefest_sys::shells::shell_profiles()
            .into_iter()
            .map(|p| {
                let program = p.program.display().to_string();
                Choice::new("terminal", p.name.clone(), move |this, window, cx| {
                    let folder = this.folder_here(cx).unwrap_or_else(|| this.home());
                    let spawn = terminal::shell(Some(p.clone()), folder);
                    this.add_terminal(spawn, DOCK, window, cx);
                })
                .detail(program)
            })
            .collect();
        self.open_picker("New terminal with", Source::Choices(choices), window, cx);
    }

    /// How many files are known, and whether git said what changed.
    #[cfg(feature = "drive")]
    pub fn known(&self) -> (usize, bool) {
        (self.index.files().len(), self.git.status.is_some())
    }

    /// The text of the terminal in the focused pane, or in the dock.
    #[cfg(feature = "drive")]
    pub fn screen(&self, cx: &App) -> String {
        let of = |id| match self.groups.get(&id)?.current()? {
            Item::Terminal(t) => Some(t.read(cx).screen()),
            _ => None,
        };
        of(self.focused).or_else(|| of(DOCK)).unwrap_or_default()
    }

    pub fn toggle_dock(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.dock_shown() {
            let front = self.focused == DOCK;
            self.hide_dock();
            if front {
                self.focus_pane(self.focused, window, cx);
            }
        } else if self.groups.get(&DOCK).is_none_or(|g| g.items.is_empty()) {
            self.new_terminal(window, cx);
        } else {
            self.show_dock();
            self.focus_pane(DOCK, window, cx);
        }
        cx.notify();
    }
}
