//! Command palette state and fuzzy filtering (nucleo-matcher).

use std::borrow::Cow;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::action::Action;
use crate::command::COMMANDS;
use hefest_core::model::task::Task;

#[derive(Debug, Clone, PartialEq)]
pub struct PaletteItem {
    /// Empty for a plugin's command.
    pub id: &'static str,
    pub title: Cow<'static, str>,
    pub action: Action,
    /// Char indices into `title` that matched the query (for highlighting).
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PaletteState {
    pub query: String,
    pub selected: usize,
    pub items: Vec<PaletteItem>,
    /// From plugins, and what sets up a project, after Hefest's own.
    more: Vec<Task>,
}

impl PaletteState {
    pub fn new() -> Self {
        Self::with(Vec::new())
    }

    pub fn with(more: Vec<Task>) -> Self {
        let mut s = Self {
            more,
            ..Self::default()
        };
        s.refilter();
        s
    }

    /// How many there are without a query.
    pub fn total(&self) -> usize {
        COMMANDS.len() + self.more.len()
    }

    fn all(&self) -> impl Iterator<Item = PaletteItem> {
        let own = COMMANDS.iter().map(|c| PaletteItem {
            id: c.id,
            title: c.title.into(),
            action: c.action.clone(),
            indices: Vec::new(),
        });
        own.chain(self.more.iter().map(|c| PaletteItem {
            id: "",
            title: c.title.clone().into(),
            action: Action::StartTask(c.clone()),
            indices: Vec::new(),
        }))
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.refilter();
    }

    pub fn selected_action(&self) -> Option<Action> {
        self.items.get(self.selected).map(|i| i.action.clone())
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        let len = self.items.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
    }

    /// Re-ranks commands for the current query. Matches on the title (with highlight
    /// indices) and falls back to the command id. An empty query lists every command in
    /// registry order.
    pub fn refilter(&mut self) {
        self.selected = 0;
        let query = self.query.trim();
        if query.is_empty() {
            self.items = self.all().collect();
            return;
        }
        let mut matcher = Matcher::new(Config::DEFAULT);
        let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored: Vec<(u32, usize, PaletteItem)> = self
            .all()
            .enumerate()
            .filter_map(|(order, mut item)| {
                let title = Utf32Str::new(&item.title, &mut buf);
                let mut indices = Vec::new();
                if let Some(score) = pattern.indices(title, &mut matcher, &mut indices) {
                    indices.sort_unstable();
                    indices.dedup();
                    item.indices = indices;
                    return Some((score, order, item));
                }
                let id = Utf32Str::new(item.id, &mut buf);
                let score = pattern.score(id, &mut matcher)?;
                Some((score, order, item))
            })
            .collect();
        // Best score first; registry order breaks ties so results are stable.
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        self.items = scored.into_iter().map(|(_, _, item)| item).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hefest_core::plugin::PluginCommand;

    #[test]
    fn empty_query_lists_everything() {
        let p = PaletteState::new();
        assert_eq!(p.items.len(), COMMANDS.len());
        assert_eq!(p.items.get(p.selected).map(|c| c.id), Some("app.quit"));
    }

    #[test]
    fn commands_of_plugins_are_found_too() {
        let pods = PluginCommand {
            title: "Kubernetes: pods".into(),
            run: "k9s".into(),
            ..PluginCommand::default()
        };
        let mut p = PaletteState::with(vec![pods.task()]);
        assert_eq!(p.items.len(), p.total());
        p.set_query("kube pods".into());
        match p.selected_action() {
            Some(Action::StartTask(t)) => assert_eq!(t.command, "k9s"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fuzzy_query_ranks_matches() {
        let mut p = PaletteState::new();
        p.set_query("splt rght".into());
        assert_eq!(
            p.items.get(p.selected).map(|c| c.id),
            Some("pane.split_right")
        );
        assert!(!p.items[0].indices.is_empty());
    }

    #[test]
    fn matches_command_ids_too() {
        let mut p = PaletteState::new();
        p.set_query("layout.save".into());
        assert_eq!(p.items.get(p.selected).map(|c| c.id), Some("layout.save"));
    }

    #[test]
    fn no_match_is_empty_and_selection_wraps() {
        let mut p = PaletteState::new();
        p.set_query("zzzzqqqq".into());
        assert!(p.items.is_empty());
        assert!(p.selected_action().is_none());
        p.move_selection(1);
        assert_eq!(p.selected, 0);

        let mut p = PaletteState::new();
        p.move_selection(-1);
        assert_eq!(p.selected, COMMANDS.len() - 1);
        p.move_selection(1);
        assert_eq!(p.selected, 0);
    }
}
