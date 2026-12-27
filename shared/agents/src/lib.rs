//! Agents as Hefest knows them: programs with an interface of their own, such as Claude Code
//! and Copilot CLI, run in a terminal. Here is what both versions of Hefest add to that.
//!
//! - [`start`]: the command that starts one, told to report what it does.
//! - [`hooks`]: those reports. The agent runs this program with `hook` for each, which writes a
//!   line to a file.
//! - [`ask`]: what an agent asks to be allowed, answered from Hefest.
//! - [`checks`]: tests an agent has to pass before it is done.
//! - [`together`]: several of them in one folder: who changes what, and which tests count.
//! - [`kiro`]: the file that lets Kiro report.
//! - [`follow`]: reads the file, and says what the agent is doing.
//! - [`live`]: agents that go on when Hefest is closed, each in a small process of its own.
//! - [`Host`] starts an agent or finds it running; [`Track`] follows one that is shown.
//! - [`Watch`]: looks at those now and then, for the windows of Hefest.
//! - [`history`]: the conversations there have been.
//! - [`specs`]: files that say what is to be built, and the tests that show whether it is.
//! - [`names`]: what to call one.
//! - [`voice`]: the voice modes the programs have themselves.
//! - [`chat`]: a conversation by voice, made of Claude Code's dictation and an answer read aloud.

pub mod ask;
pub mod chat;
pub mod checks;
pub mod follow;
pub mod history;
pub mod hooks;
mod host;
pub mod kiro;
pub mod live;
pub mod names;
pub mod specs;
pub mod start;
pub mod together;
pub mod voice;
mod watch;

pub use ask::{Answer, Asks};
pub use follow::{Follow, News};
pub use host::{BUSY, Begin, Change, Host, INITIAL, Track, With};
pub use live::Keepers;
pub use start::Start;
pub use watch::{Look, Watch};

pub use hefest_sys::now;
