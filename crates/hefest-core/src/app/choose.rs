//! A short list to choose one thing from (which project to run).

use crate::app::action::Action;
use crate::model::key::{Key, KeyCode};

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub title: String,
    pub detail: String,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choose {
    pub title: String,
    pub items: Vec<Choice>,
    pub selected: usize,
}

/// What a key did to the list.
#[derive(Debug, Clone, PartialEq)]
pub enum Chosen {
    Not,
    Cancel,
    Run(usize),
}

impl Choose {
    pub fn new(title: impl Into<String>, items: Vec<Choice>) -> Self {
        Self {
            title: title.into(),
            items,
            selected: 0,
        }
    }

    pub fn key(&mut self, key: Key) -> Chosen {
        let (count, ctrl) = (self.items.len(), key.mods.ctrl);
        match key.code {
            KeyCode::Esc => return Chosen::Cancel,
            KeyCode::Char('c') if ctrl => return Chosen::Cancel,
            KeyCode::Enter => return Chosen::Run(self.selected),
            KeyCode::Up | KeyCode::BackTab => self.go(count.saturating_sub(1)),
            KeyCode::Down | KeyCode::Tab => self.go(1),
            KeyCode::Char('p' | 'k') if ctrl => self.go(count.saturating_sub(1)),
            KeyCode::Char('n' | 'j') if ctrl => self.go(1),
            KeyCode::Char('k') => self.go(count.saturating_sub(1)),
            KeyCode::Char('j') => self.go(1),
            // Each of the first nine has its number.
            KeyCode::Char(c) => {
                let n = c.to_digit(10).map_or(0, |n| n as usize);
                if (1..=count).contains(&n) {
                    return Chosen::Run(n - 1);
                }
            }
            _ => {}
        }
        Chosen::Not
    }

    fn go(&mut self, by: usize) {
        self.selected = (self.selected + by) % self.items.len().max(1);
    }
}
