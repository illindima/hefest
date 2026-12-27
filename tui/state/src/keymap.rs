//! Key-sequence bindings ("chords") to command ids, with user overrides.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::command::{self, Command};
use hefest_core::model::key::{Key, KeyCode, format_seq};

/// The leader key: press it, let go, then one plain key. ctrl+] is a single control byte
/// (0x1d) that every terminal sends the same way in every keyboard mode, that macOS,
/// shells and Claude Code leave alone, and that Hefest takes even from terminal panes. A
/// box lists the keys that can follow; pressing it twice sends it to the pane.
pub const LEADER: &str = "ctrl+]";

/// Default bindings, built on a few rules so every key can be guessed:
///
/// - **One main modifier** (`ctrl`, or `cmd` on macOS when the terminal reports it) plus
///   the action's first letter: **P**alette, **O**pen file, **E**xplorer (file tree),
///   **F**ind, **G**it, **S**ave, **Q**uit. The editor follows the same rule (see the help
///   pane): **L** goes to a line. `shift` widens the scope: `ctrl+f` finds in the file,
///   `ctrl+shift+f` in the project.
/// - **The leader `ctrl+]`** does everything about panes and agents, from any pane,
///   terminals and agents included: a number focuses that pane, arrows move focus,
///   `shift+arrows` split towards the arrow, `x` closes, `z` zooms, `a` starts Claude Code,
///   `o` shows the agents, `H J K L` (or `m`, then arrows) move the pane. Letters match the main keys (`t` terminal, `g` git, `e` files,
///   `b` brain, `p` palette).
///
/// `ctrl+]` and `ctrl+q` never get `cmd` twins: macOS terminals keep `cmd+]` and `cmd+q`.
/// Every command is also in the palette, with or without a key.
pub const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    // App: the action's first letter.
    ("ctrl+p", "palette.open"),
    ("ctrl+o", "file.find"),
    ("ctrl+e", "filetree.toggle"),
    ("ctrl+t", "terminal.new"),
    ("ctrl+shift+t", "terminal.choose"),
    ("ctrl+shift+a", "agents.open"),
    ("ctrl+shift+b", "brain.open"),
    ("ctrl+shift+f", "search.project"),
    ("alt+f7", "search.usages"),
    ("shift+f12", "search.usages"),
    // Code navigation: ctrl+b as in JetBrains, F12 as in VS Code.
    ("ctrl+b", "nav.definition"),
    ("f12", "nav.definition"),
    ("ctrl+alt+left", "nav.back"),
    ("ctrl+alt+right", "nav.forward"),
    ("ctrl+shift+o", "workspace.open"),
    ("ctrl+g", "git.open"),
    ("ctrl+shift+g", "git.log"),
    ("f1", "help.open"),
    // Problems: F8 as in VS Code.
    ("f8", "editor.next_problem"),
    ("shift+f8", "editor.prev_problem"),
    // Lines in the editor (terminals and agents keep these keys, except ctrl+shift+d).
    ("alt+shift+up", "editor.move_line_up"),
    ("alt+shift+down", "editor.move_line_down"),
    ("ctrl+shift+d", "editor.duplicate_line"),
    ("ctrl+/", "editor.toggle_comment"),
    ("alt+shift+f", "editor.format"),
    // Suggestions come while typing; by hand with these (macOS may keep ctrl+space).
    ("ctrl+space", "editor.suggest"),
    ("alt+/", "editor.suggest"),
    ("shift+f1", "editor.info"),
    ("f5", "project.run"),
    ("shift+f5", "project.test"),
    ("ctrl+q", "app.quit"),
    // The leader. Panes: a number goes there, arrows move, shift+arrows split.
    ("ctrl+] 1", "pane.focus_1"),
    ("ctrl+] 2", "pane.focus_2"),
    ("ctrl+] 3", "pane.focus_3"),
    ("ctrl+] 4", "pane.focus_4"),
    ("ctrl+] 5", "pane.focus_5"),
    ("ctrl+] 6", "pane.focus_6"),
    ("ctrl+] 7", "pane.focus_7"),
    ("ctrl+] 8", "pane.focus_8"),
    ("ctrl+] 9", "pane.focus_9"),
    ("ctrl+] left", "pane.focus_left"),
    ("ctrl+] down", "pane.focus_down"),
    ("ctrl+] up", "pane.focus_up"),
    ("ctrl+] right", "pane.focus_right"),
    ("ctrl+] shift+right", "pane.split_right"),
    ("ctrl+] shift+down", "pane.split_down"),
    ("ctrl+] shift+left", "pane.split_left"),
    ("ctrl+] shift+up", "pane.split_up"),
    ("ctrl+] H", "pane.move_left"),
    ("ctrl+] J", "pane.move_down"),
    ("ctrl+] K", "pane.move_up"),
    ("ctrl+] L", "pane.move_right"),
    ("ctrl+] m", "pane.move"),
    ("ctrl+] x", "pane.close"),
    ("ctrl+] z", "pane.zoom"),
    ("ctrl+] shift+x", "tab.close"),
    ("ctrl+] n", "tab.new"),
    ("ctrl+] tab", "tab.next"),
    ("ctrl+] backtab", "tab.prev"),
    ("ctrl+] >", "pane.grow_width"),
    ("ctrl+] <", "pane.shrink_width"),
    ("ctrl+] +", "pane.grow_height"),
    ("ctrl+] _", "pane.shrink_height"),
    // Agents.
    ("ctrl+] a", "agent.new"),
    ("ctrl+] c", "agent.copilot"),
    ("ctrl+] o", "agents.open"),
    ("ctrl+] s", "agent.attach"),
    ("ctrl+] i", "agents.next"),
    ("ctrl+] r", "agents.history"),
    ("ctrl+] d", "agent.leave"),
    ("ctrl+] y", "agent.allow"),
    ("ctrl+] N", "agent.deny"),
    ("ctrl+] A", "agent.there"),
    // The main views, by the same letters as their own keys.
    ("ctrl+] t", "terminal.new"),
    ("ctrl+] g", "git.open"),
    ("ctrl+] w", "worktrees.open"),
    ("ctrl+] u", "tasks.open"),
    ("ctrl+] e", "filetree.toggle"),
    ("ctrl+] b", "brain.open"),
    ("ctrl+] f", "file.find"),
    ("ctrl+] v", "file.preview"),
    ("ctrl+] p", "palette.open"),
    ("ctrl+] ?", "help.open"),
    ("ctrl+] [", "terminal.copy_mode"),
    ("ctrl+] ctrl+]", "terminal.send_prefix"),
    // Twins of the ctrl+shift keys: terminals without the kitty keyboard protocol send
    // ctrl+shift+t exactly like ctrl+t, so each of those has a leader key too.
    ("ctrl+] T", "terminal.choose"),
    ("ctrl+] F", "search.project"),
    ("ctrl+] O", "workspace.open"),
    ("ctrl+] G", "git.log"),
    ("ctrl+] D", "editor.duplicate_line"),
    // Aliases for vim hands: h j k l move, | and - split.
    ("ctrl+] h", "pane.focus_left"),
    ("ctrl+] j", "pane.focus_down"),
    ("ctrl+] k", "pane.focus_up"),
    ("ctrl+] l", "pane.focus_right"),
    ("ctrl+] |", "pane.split_right"),
    ("ctrl+] -", "pane.split_down"),
    ("f6", "pane.focus_next"),
    ("shift+f6", "pane.focus_prev"),
    ("ctrl+pagedown", "tab.next"),
    ("ctrl+pageup", "tab.prev"),
];

/// `cmd+<key>` combinations macOS terminals keep for themselves (quit, close, new tab,
/// new window, copy, paste, hide, minimize). No default `cmd` twin is made for these, so
/// hints never suggest a key that would act on the terminal instead of Hefest.
/// (`cmd+[` / `cmd+]` move between iTerm2's own split panes, `cmd+shift+d` makes one.)
pub const TERMINAL_RESERVED_CMD: &[char] = &['q', 'w', 't', 'n', 'c', 'v', 'h', 'm', 'd', '[', ']'];

#[derive(Debug, Clone, Default)]
pub struct Keymap {
    bindings: HashMap<Vec<Key>, &'static Command>,
    prefixes: HashSet<Vec<Key>>,
    /// Shortcuts are shown (and twinned) with `cmd` instead of `ctrl`.
    primary_cmd: bool,
    /// Display preference per sequence: user bindings (0), then defaults in declaration
    /// order, so hints show the main key (`ctrl+] left`) before an alias (`ctrl+] h`).
    rank: HashMap<Vec<Key>, usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// The sequence completed a binding.
    Command(&'static Command),
    /// The sequence is a prefix of a binding; wait for more keys.
    Pending,
    /// A single key with no binding: forward it to the focused pane.
    Forward(Key),
    /// A multi-key sequence that matches nothing (or `esc` cancelled it).
    Cancelled(Vec<Key>),
}

impl Keymap {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn defaults() -> Self {
        Self::defaults_for(false)
    }

    /// The defaults; with `primary_cmd`, every binding starting with `ctrl+<x>` also gets a
    /// `cmd+<x>` twin (except terminal-reserved keys), and hints prefer it.
    pub fn defaults_for(primary_cmd: bool) -> Self {
        let mut km = Self {
            primary_cmd,
            ..Self::empty()
        };
        for (i, (seq, id)) in DEFAULT_BINDINGS.iter().enumerate() {
            // Defaults are compile-time data covered by tests, so failures cannot happen here.
            if let (Ok(keys), Some(cmd)) = (Key::parse_seq(seq), command::find(id)) {
                km.rank.insert(keys.clone(), i + 1);
                if primary_cmd
                    && let Some(first) = keys.first()
                    && let Some(twin) = cmd_twin(*first)
                {
                    let mut twin_seq = keys.clone();
                    twin_seq[0] = twin;
                    km.rank.insert(twin_seq.clone(), i + 1);
                    km.insert(twin_seq, cmd);
                }
                km.insert(keys, cmd);
            }
        }
        km
    }

    pub fn primary_cmd(&self) -> bool {
        self.primary_cmd
    }

    /// Defaults plus user overrides (`seq -> command id`; an empty id unbinds `seq`).
    /// Returns human-readable warnings for entries that could not be applied.
    pub fn with_overrides(overrides: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        Self::with_options(overrides, false)
    }

    pub fn with_options(
        overrides: &BTreeMap<String, String>,
        primary_cmd: bool,
    ) -> (Self, Vec<String>) {
        let mut km = Self::defaults_for(primary_cmd);
        let mut warnings = Vec::new();
        for (seq, id) in overrides {
            let keys = match Key::parse_seq(seq) {
                Ok(keys) => keys,
                Err(e) => {
                    warnings.push(format!("keymap: invalid key sequence `{seq}`: {e}"));
                    continue;
                }
            };
            if id.is_empty() {
                km.remove(&keys);
                continue;
            }
            match command::find(id) {
                Some(cmd) => {
                    km.rank.insert(keys.clone(), 0);
                    km.insert(keys, cmd);
                }
                None => warnings.push(format!("keymap: unknown command `{id}` for `{seq}`")),
            }
        }
        (km, warnings)
    }

    pub fn insert(&mut self, keys: Vec<Key>, cmd: &'static Command) {
        self.bindings.insert(keys, cmd);
        self.rebuild_prefixes();
    }

    pub fn remove(&mut self, keys: &[Key]) {
        self.bindings.remove(keys);
        self.rebuild_prefixes();
    }

    fn rebuild_prefixes(&mut self) {
        self.prefixes = self
            .bindings
            .keys()
            .flat_map(|seq| (1..seq.len()).map(move |n| seq[..n].to_vec()))
            .collect();
    }

    /// Feeds one key. `pending` holds the keys typed so far in the current chord and is
    /// updated in place.
    pub fn feed(&self, pending: &mut Vec<Key>, key: Key) -> Resolution {
        if !pending.is_empty() && key == Key::plain(KeyCode::Esc) {
            return Resolution::Cancelled(std::mem::take(pending));
        }
        pending.push(key);
        if let Some(cmd) = self.bindings.get(pending.as_slice()) {
            // A full match wins even if it is also a prefix: keeps behaviour predictable.
            pending.clear();
            return Resolution::Command(cmd);
        }
        if self.prefixes.contains(pending.as_slice()) {
            return Resolution::Pending;
        }
        // People keep the modifier held through a chord (`ctrl+]` then `ctrl+left`, like
        // vim's `<C-w><C-l>`): if the held key matches nothing, try it without the
        // modifier the chord started with.
        if pending.len() > 1
            && let Some(first) = pending.first().copied()
        {
            let mut plain = key;
            plain.mods.ctrl &= !first.mods.ctrl;
            plain.mods.cmd &= !first.mods.cmd;
            plain.mods.alt &= !first.mods.alt;
            if plain != key {
                let n = pending.len();
                pending[n - 1] = plain;
                if let Some(cmd) = self.bindings.get(pending.as_slice()) {
                    pending.clear();
                    return Resolution::Command(cmd);
                }
                if self.prefixes.contains(pending.as_slice()) {
                    return Resolution::Pending;
                }
                pending[n - 1] = key;
            }
        }
        let seq = std::mem::take(pending);
        if seq.len() == 1 {
            Resolution::Forward(key)
        } else {
            Resolution::Cancelled(seq)
        }
    }

    /// The bindings of a command, formatted, main one first: the primary modifier (`cmd`
    /// or `ctrl`), then user bindings, then defaults in declaration order.
    pub fn bindings_for(&self, id: &str) -> Vec<String> {
        let mut out: Vec<(bool, usize, String)> = self
            .bindings
            .iter()
            .filter(|(_, c)| c.id == id)
            .map(|(k, _)| {
                let has_cmd = k.iter().any(|k| k.mods.cmd);
                let rank = self.rank.get(k).copied().unwrap_or(0);
                (has_cmd != self.primary_cmd, rank, format_seq(k))
            })
            .collect();
        out.sort();
        out.into_iter().map(|(_, _, s)| s).collect()
    }

    /// What can follow `prefix`: (next key, command), best-ranked binding per command first.
    /// For the box that appears after the leader.
    pub fn continuations(&self, prefix: &[Key]) -> Vec<(Key, &'static Command)> {
        let mut out: Vec<(usize, Key, &'static Command)> = self
            .bindings
            .iter()
            .filter(|(k, _)| k.len() == prefix.len() + 1 && k.starts_with(prefix))
            .map(|(k, c)| (self.rank.get(k).copied().unwrap_or(0), k[prefix.len()], *c))
            .collect();
        out.sort_by_key(|(rank, key, _)| (*rank, *key));
        out.into_iter().map(|(_, k, c)| (k, c)).collect()
    }

    /// All bindings, sorted by command order in the registry, then by sequence.
    pub fn all(&self) -> Vec<(String, &'static Command)> {
        let order = |c: &Command| command::COMMANDS.iter().position(|x| x.id == c.id);
        let mut out: Vec<_> = self
            .bindings
            .iter()
            .map(|(k, c)| (order(c), k.len(), format_seq(k), *c))
            .collect();
        out.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
        out.into_iter().map(|(_, _, s, c)| (s, c)).collect()
    }
}

/// `ctrl+<x>` → `cmd+<x>`, unless the terminal would take it.
fn cmd_twin(k: Key) -> Option<Key> {
    let KeyCode::Char(c) = k.code else {
        return None;
    };
    let only_ctrl = k.mods.ctrl && !k.mods.alt && !k.mods.cmd;
    (only_ctrl && !TERMINAL_RESERVED_CMD.contains(&c.to_ascii_lowercase())).then(|| {
        Key::new(
            k.code,
            hefest_core::model::key::Mods {
                ctrl: false,
                cmd: true,
                ..k.mods
            },
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every default binding runs its own command (none hides another), and every bound
    /// command has a key that any terminal can send: without the kitty keyboard protocol
    /// `ctrl+shift+t` arrives as `ctrl+t` and `cmd` never arrives at all.
    #[test]
    fn every_default_binding_works_and_each_command_has_a_key_any_terminal_sends() {
        let km = Keymap::defaults();
        for (seq, id) in DEFAULT_BINDINGS {
            let mut pending = Vec::new();
            let mut last = None;
            for key in Key::parse_seq(seq).unwrap() {
                last = Some(km.feed(&mut pending, key));
            }
            match last {
                Some(Resolution::Command(c)) => assert_eq!(c.id, *id, "{seq}"),
                other => panic!("{seq} -> {other:?}, expected {id}"),
            }
        }
        let any_terminal = |k: &Key| {
            let shifted_ctrl =
                k.mods.ctrl && matches!(k.code, KeyCode::Char(c) if c.is_ascii_uppercase());
            !(k.mods.cmd || shifted_ctrl)
        };
        let ids: std::collections::BTreeSet<&str> =
            DEFAULT_BINDINGS.iter().map(|(_, id)| *id).collect();
        for id in ids {
            let ok = DEFAULT_BINDINGS
                .iter()
                .filter(|(_, i)| *i == id)
                .any(|(seq, _)| Key::parse_seq(seq).unwrap().iter().all(any_terminal));
            assert!(ok, "{id}: only keys that need the kitty keyboard protocol");
        }
    }

    #[test]
    fn modifier_may_stay_held_through_a_chord() {
        let km = Keymap::defaults();
        let mut pending = Vec::new();
        let seq = Key::parse_seq("ctrl+] ctrl+left").unwrap();
        assert_eq!(km.feed(&mut pending, seq[0]), Resolution::Pending);
        match km.feed(&mut pending, seq[1]) {
            Resolution::Command(c) => assert_eq!(c.id, "pane.focus_left"),
            other => panic!("{other:?}"),
        }
        // ctrl+] ctrl+| and ctrl+] ctrl+x work the same way.
        for (keys, id) in [
            ("ctrl+] ctrl+|", "pane.split_right"),
            ("ctrl+] ctrl+x", "pane.close"),
        ] {
            let seq = Key::parse_seq(keys).unwrap();
            km.feed(&mut pending, seq[0]);
            match km.feed(&mut pending, seq[1]) {
                Resolution::Command(c) => assert_eq!(c.id, id),
                other => panic!("{keys}: {other:?}"),
            }
        }
        // A binding that really uses the modifier still wins: ctrl+] shift+arrow splits.
        let seq = Key::parse_seq("ctrl+] shift+left").unwrap();
        km.feed(&mut pending, seq[0]);
        match km.feed(&mut pending, seq[1]) {
            Resolution::Command(c) => assert_eq!(c.id, "pane.split_left"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn cmd_twins_skip_terminal_keys_and_lead_hints() {
        let km = Keymap::defaults_for(true);
        // cmd+] moves between iTerm2's panes: the leader stays ctrl+].
        assert_eq!(km.bindings_for("agent.new"), vec!["ctrl+] a"]);
        assert_eq!(
            km.bindings_for("palette.open"),
            vec!["cmd+p", "ctrl+p", "ctrl+] p"]
        );
        assert_eq!(
            km.bindings_for("file.find"),
            vec!["cmd+o", "ctrl+o", "ctrl+] f"]
        );
        assert_eq!(
            km.bindings_for("search.project"),
            vec!["cmd+shift+f", "ctrl+shift+f", "ctrl+] shift+f"]
        );
        // cmd+q / cmd+w belong to the terminal app: only ctrl.
        assert_eq!(km.bindings_for("app.quit"), vec!["ctrl+q"]);
        assert_eq!(km.bindings_for("pane.zoom"), vec!["ctrl+] z"]);
        assert_eq!(
            Keymap::defaults().bindings_for("palette.open"),
            vec!["ctrl+p", "ctrl+] p"]
        );
    }

    #[test]
    fn default_bindings_are_all_valid() {
        for (seq, id) in DEFAULT_BINDINGS {
            assert!(Key::parse_seq(seq).is_ok(), "bad sequence {seq}");
            assert!(command::find(id).is_some(), "unknown command {id}");
        }
        assert_eq!(Keymap::defaults().bindings.len(), DEFAULT_BINDINGS.len());
    }

    #[test]
    fn chord_resolution() {
        let km = Keymap::defaults();
        let mut pending = Vec::new();
        assert_eq!(km.feed(&mut pending, Key::ctrl(']')), Resolution::Pending);
        assert_eq!(pending, vec![Key::ctrl(']')]);
        match km.feed(&mut pending, Key::char('|')) {
            Resolution::Command(c) => assert_eq!(c.id, "pane.split_right"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(pending.is_empty());
    }

    #[test]
    fn unbound_keys_forward_or_cancel() {
        let km = Keymap::defaults();
        let mut pending = Vec::new();
        assert_eq!(
            km.feed(&mut pending, Key::char('a')),
            Resolution::Forward(Key::char('a'))
        );
        km.feed(&mut pending, Key::ctrl(']'));
        assert_eq!(
            km.feed(&mut pending, Key::char('!')),
            Resolution::Cancelled(vec![Key::ctrl(']'), Key::char('!')])
        );
        km.feed(&mut pending, Key::ctrl(']'));
        assert_eq!(
            km.feed(&mut pending, Key::plain(KeyCode::Esc)),
            Resolution::Cancelled(vec![Key::ctrl(']')])
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn shifted_chord_matches() {
        let km = Keymap::defaults();
        let mut pending = Vec::new();
        // Terminals report shift+x as 'X', 'X'+SHIFT or 'x'+SHIFT; all mean "ctrl+] shift+x".
        for shifted in [
            Key::new(KeyCode::Char('x'), hefest_core::model::key::Mods::SHIFT),
            Key::new(KeyCode::Char('X'), hefest_core::model::key::Mods::SHIFT),
            Key::char('X'),
        ] {
            km.feed(&mut pending, Key::ctrl(']'));
            match km.feed(&mut pending, shifted) {
                Resolution::Command(c) => assert_eq!(c.id, "tab.close"),
                other => panic!("unexpected {other:?}"),
            }
        }
        // Likewise "ctrl+shift+f" however the terminal spells it.
        let k = Key::new(
            KeyCode::Char('f'),
            hefest_core::model::key::Mods {
                shift: true,
                ..hefest_core::model::key::Mods::CTRL
            },
        );
        match km.feed(&mut pending, k) {
            Resolution::Command(c) => assert_eq!(c.id, "search.project"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn overrides_rebind_unbind_and_warn() {
        let mut o = BTreeMap::new();
        o.insert("ctrl+k".to_string(), "palette.open".to_string());
        o.insert("ctrl+p".to_string(), String::new());
        o.insert("ctrl+nope+x".to_string(), "app.quit".to_string());
        o.insert("ctrl+j".to_string(), "no.such.command".to_string());
        let (km, warnings) = Keymap::with_overrides(&o);
        assert_eq!(warnings.len(), 2);
        assert_eq!(km.bindings_for("palette.open"), vec!["ctrl+k", "ctrl+] p"]);
    }

    #[test]
    fn all_is_sorted_by_registry_order() {
        let km = Keymap::defaults();
        let all = km.all();
        assert_eq!(all[0].1.id, "app.quit");
    }

    #[test]
    fn the_leader_lists_what_follows_and_sends_itself() {
        let km = Keymap::defaults();
        let leader = Key::parse_seq(LEADER).unwrap();
        let next = km.continuations(&leader);
        // Main keys first (declaration order), each command once per key.
        assert_eq!(next[0].1.id, "pane.focus_1");
        assert!(
            next.iter()
                .any(|(k, c)| *k == Key::char('a') && c.id == "agent.new")
        );
        // Pressed twice it goes to the pane, however the terminal reported it.
        let mut pending = Vec::new();
        km.feed(&mut pending, Key::ctrl(']'));
        let legacy = Key::new(KeyCode::Char('5'), hefest_core::model::key::Mods::CTRL);
        match km.feed(&mut pending, legacy) {
            Resolution::Command(c) => assert_eq!(c.id, "terminal.send_prefix"),
            other => panic!("{other:?}"),
        }
    }
}
