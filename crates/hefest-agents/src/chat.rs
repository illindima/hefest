//! Talking with Claude Code without a hand on the keys. It has dictation for everybody, and calls only
//! for a few accounts, so Hefest makes a conversation of the first: the program listens, a pause
//! sends what was said, its answer is read aloud, and it listens again.
//!
//! This decides what comes next, from what can be seen. It touches nothing itself.

use std::time::{Duration, Instant};

use hefest_core::AgentStatus;

use crate::voice::Seen;

/// So long one is quiet before it counts as said.
pub const PAUSE: Duration = Duration::from_millis(1800);
/// So long it may take to begin to listen.
const PATIENCE: Duration = Duration::from_secs(8);
/// The microphone is not open for nobody.
const NOBODY: Duration = Duration::from_secs(45);
/// So long the words may take to be written, or to be taken by the agent.
const SLOW: Duration = Duration::from_secs(15);
/// A word that is gone from the screen may only be drawn anew.
const GONE: Duration = Duration::from_millis(700);
/// After an answer without words: it is only just done.
const BREATH: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Listen,
    /// What was said is being written.
    Write,
    /// The agent works on it.
    Work,
    /// The answer is read aloud.
    Speak,
}

/// How things are.
#[derive(Debug, Clone)]
pub struct See {
    pub now: Instant,
    pub dictation: Seen,
    /// What is in the prompt, see [`crate::voice::spoken`].
    pub words: String,
    pub prompt_empty: bool,
    pub status: AgentStatus,
    /// It wants an answer only its own keys or buttons give.
    pub asks: bool,
    /// How many answers it has given.
    pub answers: u64,
    /// How often the user typed into it.
    pub typed: usize,
    pub speaking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Nothing,
    /// Press what makes it listen.
    Listen,
    /// Let go: that was all.
    Hush,
    Send,
    ReadAnswer,
    /// Say that it waits for a yes on the screen. It is never given by voice.
    TellThatItAsks,
    End(Option<&'static str>),
}

#[derive(Debug)]
pub struct Chat {
    pub phase: Phase,
    /// Since when it is in this phase.
    since: Instant,
    /// What was in the prompt before, such as a hint.
    base: String,
    words: String,
    /// When the words last changed.
    changed: Instant,
    /// It did listen, and when that was last seen.
    heard: Option<Instant>,
    typed: usize,
    answers: u64,
    /// It took what was said.
    took: bool,
    told: bool,
}

impl Chat {
    /// The keys that make it listen were just pressed.
    pub fn new(s: &See) -> Self {
        Self {
            phase: Phase::Listen,
            since: s.now,
            base: s.words.clone(),
            words: String::new(),
            changed: s.now,
            heard: None,
            typed: s.typed,
            answers: s.answers,
            took: false,
            told: false,
        }
    }

    fn go(&mut self, to: Phase, now: Instant) {
        (self.phase, self.since) = (to, now);
    }

    /// Whether the user typed since it began to listen.
    pub fn by_hand(&self, typed: usize) -> bool {
        typed != self.typed
    }

    pub fn look(&mut self, s: &See) -> Do {
        let after = |t: Instant| s.now.saturating_duration_since(t);
        let waited = after(self.since);
        let by_hand = self.by_hand(s.typed);
        match self.phase {
            // The user goes on by hand, or something came up.
            Phase::Listen | Phase::Write if by_hand || s.asks => Do::End(None),
            Phase::Listen => {
                match s.dictation {
                    Seen::Listening => self.heard = Some(s.now),
                    Seen::Writing => {
                        self.go(Phase::Write, s.now);
                        return Do::Hush;
                    }
                    _ => {}
                }
                let Some(heard) = self.heard else {
                    return match waited > PATIENCE {
                        true => Do::End(Some(
                            "did not start to listen. If it says why, that is in its terminal",
                        )),
                        false => Do::Nothing,
                    };
                };
                if s.words != self.words && s.words != self.base {
                    self.words.clone_from(&s.words);
                    self.changed = s.now;
                }
                let said = !self.words.is_empty();
                let stopped = after(heard) > GONE;
                if said && (stopped || after(self.changed) > PAUSE) {
                    self.go(Phase::Write, s.now);
                    return Do::Hush;
                }
                match stopped || waited > NOBODY {
                    true => Do::End(Some("heard nothing, so the voice chat ended")),
                    false => Do::Nothing,
                }
            }
            Phase::Write => {
                if s.dictation != Seen::No {
                    self.heard = Some(s.now);
                }
                if waited > SLOW {
                    return Do::End(Some("did not write down what you said"));
                }
                if self.heard.is_some_and(|t| after(t) < GONE) || waited < GONE {
                    return Do::Nothing;
                }
                self.go(Phase::Work, s.now);
                (self.took, self.told) = (false, false);
                // It can be set to send by itself.
                match s.prompt_empty {
                    true => Do::Nothing,
                    false => Do::Send,
                }
            }
            Phase::Work => {
                if s.asks {
                    self.took = true;
                    return match std::mem::replace(&mut self.told, true) {
                        true => Do::Nothing,
                        false => Do::TellThatItAsks,
                    };
                }
                self.told = false;
                if s.answers > self.answers {
                    self.answers = s.answers;
                    self.go(Phase::Speak, s.now);
                    return Do::ReadAnswer;
                }
                match s.status {
                    AgentStatus::Working => self.took = true,
                    // Somebody stopped it.
                    AgentStatus::Idle if self.took => return Do::End(None),
                    _ if !self.took && waited > SLOW => {
                        return Do::End(Some("did not take what you said. Look at its prompt"));
                    }
                    _ => {}
                }
                Do::Nothing
            }
            Phase::Speak => {
                if s.asks {
                    self.go(Phase::Work, s.now);
                    return Do::Nothing;
                }
                // Not while it is read: it would hear itself.
                if s.speaking || waited < BREATH {
                    return Do::Nothing;
                }
                if !s.prompt_empty {
                    return Do::End(Some("has something in its prompt, so the voice chat ended"));
                }
                *self = Self::new(s);
                Do::Listen
            }
        }
    }
}

/// So much of an answer is read. The rest is on the screen.
const MOST: usize = 700;

/// An answer as one would say it: without its marks, and without code.
pub fn aloud(answer: &str) -> String {
    let mut out = String::new();
    let (mut code, mut left_out) = (false, false);
    for line in answer.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            left_out = true;
            continue;
        }
        if code || line.starts_with('|') {
            left_out = true;
            continue;
        }
        let line = line.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
        let line = plain(line);
        if !line.chars().any(char::is_alphanumeric) {
            continue;
        }
        out.push_str(line.trim_end());
        // A pause where the line ends.
        out.push_str(
            match line.trim_end().ends_with(['.', '!', '?', ':', ',', ';']) {
                true => " ",
                false => ". ",
            },
        );
    }
    let mut out = out.trim().to_string();
    if out.chars().count() > MOST {
        let end = out.char_indices().nth(MOST).map_or(out.len(), |c| c.0);
        let whole = out[..end].rfind(['.', '!', '?']).map_or(end, |i| i + 1);
        out.truncate(whole);
        left_out = true;
    }
    if left_out {
        let more = if out.is_empty() {
            "The answer"
        } else {
            " The rest"
        };
        out.push_str(more);
        out.push_str(" is on the screen.");
    }
    out
}

/// Without backticks and stars, and of a link only its name. Square brackets can be orders to the
/// voice of macOS.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find("](") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..].split_once(')').map_or("", |r| r.1);
    }
    out.push_str(rest);
    out.retain(|c| !matches!(c, '`' | '*' | '[' | ']') && !c.is_control());
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    struct Talk {
        see: See,
        chat: Chat,
    }

    impl Talk {
        fn new() -> Self {
            let see = See {
                now: Instant::now(),
                dictation: Seen::No,
                words: "Tryfixlint".into(),
                prompt_empty: true,
                status: AgentStatus::Idle,
                asks: false,
                answers: 3,
                typed: 1,
                speaking: false,
            };
            let chat = Chat::new(&see);
            Self { see, chat }
        }

        /// Looks every 160 ms, as the app does, until something is to be done.
        fn after(&mut self, seconds: f32) -> Do {
            for _ in 0..(seconds / 0.16).ceil() as u32 {
                self.see.now += Duration::from_millis(160);
                let what = self.chat.look(&self.see);
                if what != Do::Nothing {
                    return what;
                }
            }
            Do::Nothing
        }

        fn say(&mut self, words: &str) {
            self.see.dictation = Seen::Listening;
            self.see.words = words.into();
        }

        fn sent(&mut self) {
            self.say("fixit");
            assert_eq!(self.after(3.), Do::Hush);
            self.see.dictation = Seen::Writing;
            assert_eq!(self.after(1.), Do::Nothing);
            self.see.dictation = Seen::No;
            self.see.prompt_empty = false;
            assert_eq!(self.after(2.), Do::Send);
            self.see.prompt_empty = true;
            self.see.status = AgentStatus::Working;
        }
    }

    #[test]
    fn a_pause_sends_and_an_answer_is_read_before_it_listens_again() {
        let mut t = Talk::new();
        t.see.dictation = Seen::Starting;
        assert_eq!(t.after(1.), Do::Nothing);
        // A hint in the prompt is nothing that was said.
        t.say("Tryfixlint");
        assert_eq!(t.after(5.), Do::Nothing);
        // As long as there are new words, it goes on.
        for words in ["fix", "fixthe", "fixtheround", "fixtherounding"] {
            t.say(words);
            assert_eq!(t.after(1.5), Do::Nothing);
        }
        assert_eq!(t.after(1.), Do::Hush);
        t.see.dictation = Seen::No;
        t.see.prompt_empty = false;
        assert_eq!(t.after(2.), Do::Send);
        (t.see.prompt_empty, t.see.status) = (true, AgentStatus::Working);
        assert_eq!(t.after(300.), Do::Nothing);
        (t.see.answers, t.see.status) = (4, AgentStatus::Done);
        assert_eq!(t.after(1.), Do::ReadAnswer);
        t.see.speaking = true;
        assert_eq!(t.after(60.), Do::Nothing);
        t.see.speaking = false;
        assert_eq!(t.after(1.), Do::Listen);
        t.sent();
        assert_eq!(t.chat.phase, Phase::Work);
    }

    #[test]
    fn a_question_is_never_answered_by_voice() {
        let mut t = Talk::new();
        t.sent();
        t.after(1.);
        (t.see.asks, t.see.status) = (true, AgentStatus::NeedsYou);
        assert_eq!(t.after(1.), Do::TellThatItAsks);
        // Nothing is pressed, however long it takes.
        assert_eq!(t.after(600.), Do::Nothing);
        (t.see.asks, t.see.status) = (false, AgentStatus::Working);
        assert_eq!(t.after(5.), Do::Nothing);
        // While it listens a key would be an answer.
        let mut t = Talk::new();
        t.say("yes");
        t.see.asks = true;
        assert_eq!(t.after(1.), Do::End(None));
    }

    #[test]
    fn it_ends_when_nobody_talks_or_somebody_types() {
        let ends = |t: &mut Talk, s| matches!(t.after(s), Do::End(Some(_)));
        let mut t = Talk::new();
        assert!(ends(&mut t, 9.), "it never listened");
        let mut t = Talk::new();
        t.say("");
        assert_eq!(t.after(40.), Do::Nothing);
        assert!(ends(&mut t, 10.));
        let mut t = Talk::new();
        t.say("fix");
        t.after(0.5);
        t.see.typed += 1;
        assert_eq!(t.after(1.), Do::End(None));
        // Stopped with Escape.
        let mut t = Talk::new();
        t.sent();
        t.after(1.);
        t.see.status = AgentStatus::Idle;
        assert_eq!(t.after(1.), Do::End(None));
        // What is in the prompt by then is not sent along.
        let mut t = Talk::new();
        t.sent();
        t.see.answers += 1;
        t.after(1.);
        t.see.prompt_empty = false;
        assert!(ends(&mut t, 3.));
    }

    #[test]
    fn it_may_send_by_itself() {
        let mut t = Talk::new();
        t.say("fixtherounding");
        assert_eq!(t.after(3.), Do::Hush);
        t.see.dictation = Seen::No;
        assert_eq!(t.after(2.), Do::Nothing);
        assert_eq!(t.chat.phase, Phase::Work);
        t.see.answers += 1;
        assert_eq!(t.after(1.), Do::ReadAnswer);
    }

    #[test]
    fn an_answer_is_said_without_its_marks() {
        let answer = "## Done\n\nI fixed `round()` in [cart.ts](src/cart.ts).\n\n```ts\nlet a = 1;\n```\n\n- **Two** tests\n- All pass!\n\n| a | b |\n|---|---|\n";
        assert_eq!(
            aloud(answer),
            "Done. I fixed round() in cart.ts. Two tests. All pass! The rest is on the screen."
        );
        assert_eq!(aloud("Yes."), "Yes.");
        assert_eq!(aloud("```\nls\n```"), "The answer is on the screen.");
        assert_eq!(aloud(""), "");
        assert!(!aloud("a [[volm 9]] b").contains('['));
        let long = aloud(&"Це речення. ".repeat(200));
        assert!(
            long.chars().count() < MOST + 40
                && long.ends_with("речення. The rest is on the screen.")
        );
    }
}
