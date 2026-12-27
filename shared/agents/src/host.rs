//! Starts agents, or finds those that are running, and follows each one while it is shown.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hefest_core::AgentStatus;
use hefest_core::config::AgentsConfig;
use hefest_core::model::agent::{AgentInfo, Request};
use hefest_term::Spawn;
use hefest_term::keep::Open;

use crate::ask::Asked;
use crate::follow::{Follow, News};
use crate::live::Keepers;
use crate::start::{Start, events};
use crate::together::Did;
use crate::{names, now};

/// A terminal this quiet is drawn: what is typed arrives where it should.
const REST: Duration = Duration::from_millis(700);
/// Agents that do not report: output this recent means working...
pub const BUSY: Duration = Duration::from_millis(1500);
/// ...and after this long working, going quiet means done (shorter bursts are typing).
const WORKED: Duration = Duration::from_secs(4);
/// Only sustained output is work: a few characters are you typing.
const SUSTAINED: Duration = Duration::from_millis(800);
/// One that ends this soon, without a word, could not start.
const AT_ONCE: Duration = Duration::from_secs(8);
/// One that ends this soon is started without its conversation the next time.
const SOON: Duration = Duration::from_secs(10);

/// Where a run of Hefest has things for its agents.
#[derive(Debug, Clone, Default)]
pub struct Host {
    /// A folder of this run, for agents that end with it. Without one they do not report.
    pub dir: Option<PathBuf>,
    /// For those that go on.
    pub keepers: Option<Keepers>,
    /// Hefest's own folder for such things.
    pub state_dir: Option<PathBuf>,
    /// Where conversations are noted.
    pub history: Option<PathBuf>,
    /// Where trust and the tests agents have to pass are kept.
    pub data_dir: Option<PathBuf>,
    /// This program, which their hooks run.
    pub hefest: PathBuf,
    /// What else their environment has.
    pub env: Vec<(String, String)>,
}

/// How to show an agent.
pub struct Begin {
    pub spawn: Spawn,
    /// With this it is shown through its keeper; without, it runs in the window's terminal.
    pub open: Option<Open>,
}

impl std::fmt::Debug for Begin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Begin")
            .field("spawn", &self.spawn)
            .field("kept", &self.open.is_some())
            .finish()
    }
}

/// What an agent is started with.
#[derive(Debug, Clone, Copy)]
pub struct With<'a> {
    /// Tells it from the others of this run.
    pub id: u64,
    /// Where it works.
    pub folder: &'a Path,
    /// Other folders it may read and change: those that are open with it.
    pub more: &'a [PathBuf],
    pub config: &'a AgentsConfig,
    /// The notes it is given, if any.
    pub brain: Option<&'a hefest_brain::Dirs>,
}

impl Host {
    /// For the files of one agent.
    fn files(&self, id: u64) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(id.to_string()))
    }

    /// Finds the agent if it is running, or starts it. `info` learns what is known of it.
    pub fn begin(
        &self,
        info: &mut AgentInfo,
        track: &mut Track,
        with: With<'_>,
    ) -> Result<Begin, String> {
        track.begun();
        if let Some((keepers, id)) = self.keepers.as_ref().zip(self.find(info, track)) {
            let spawn = Spawn {
                name: info.name.clone(),
                program: PathBuf::new(),
                args: Vec::new(),
                cwd: with.folder.to_path_buf(),
                env: Vec::new(),
            };
            let open = Some(keepers.join(&id));
            return Ok(Begin { spawn, open });
        }
        let keepers = self.keepers.as_ref();
        let keepers = keepers.filter(|_| with.config.keep_running && !track.here);
        let kept = keepers.and_then(|k| Some((k, k.make()?)));
        info.live = kept.as_ref().map(|(_, id)| id.clone());
        let files = match &kept {
            Some((k, id)) => Some(k.folder(id)),
            None => self.files(with.id),
        };
        let start = Start {
            info,
            folder: with.folder,
            config: with.config,
            brain: with.brain,
            more: with.more,
            hefest: &self.hefest,
            files: files.as_deref(),
            state_dir: self.state_dir.as_deref(),
            history: self.history.as_deref(),
            data_dir: self.data_dir.as_deref(),
            report: track.failed < 2,
            pane: with.id,
        };
        let mut spawn = start.spawn()?;
        spawn.env.extend(self.env.iter().cloned());
        track.follow = files.map(|f| Follow::new(events(&f)));
        let open = kept.map(|(k, id)| k.start(&id, &info.program, &spawn, INITIAL));
        Ok(Begin { spawn, open })
    }

    /// Its id if the agent is running already. `info` learns what it does.
    pub fn find(&self, info: &mut AgentInfo, track: &mut Track) -> Option<String> {
        let keepers = self.keepers.as_ref()?;
        let live = info.live.clone().filter(|id| keepers.is_live(id));
        // Another window may have started it again since. A conversation cannot be had twice.
        let live = live.or_else(|| keepers.having(info.session.as_ref()?))?;
        let record = keepers.record(&live)?;
        let (follow, last) = Follow::join(events(&keepers.folder(&live)));
        info.name = record.name;
        let looked = info.since;
        match last {
            Some(n) => {
                info.seen = !n.status.wants_you() || n.at <= looked;
                (info.status, info.detail, info.since) = (n.status, n.detail, n.at);
                info.session = n.session.or(info.session.take());
            }
            None => {
                let quiet = !info.has_hooks();
                info.status = if quiet {
                    AgentStatus::Idle
                } else {
                    AgentStatus::Starting
                };
                (info.seen, info.since) = (true, record.started);
            }
        }
        track.follow = Some(follow);
        track.joined = true;
        info.live = Some(live.clone());
        Some(live)
    }
}

/// The size of a terminal until it is first drawn.
pub const INITIAL: (u16, u16) = (100, 30);

/// Something an agent did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub status: AgentStatus,
    /// None: as it was.
    pub detail: Option<String>,
    pub session: Option<String>,
    pub at: u64,
}

impl Change {
    fn to(status: AgentStatus) -> Self {
        Self {
            status,
            detail: Some(String::new()),
            session: None,
            at: now(),
        }
    }
}

impl From<News> for Change {
    fn from(n: News) -> Self {
        Self {
            status: n.status,
            detail: Some(n.detail),
            session: n.session,
            at: n.at,
        }
    }
}

/// Follows an agent that is shown. One that does not report gets a status from its terminal:
/// output means working, a quiet terminal after work means done, and the bell means it wants
/// you.
#[derive(Debug)]
pub struct Track {
    follow: Option<Follow>,
    started: Instant,
    /// It was running before it was shown here.
    joined: bool,
    last_output: Option<Instant>,
    busy_since: Instant,
    /// Copilot only: starts that ended at once, each tried again with less asked of it.
    failed: u8,
    /// It cannot have a process of its own, so it runs in the window's.
    here: bool,
    /// What to type for the user once it listens.
    ask: Option<String>,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            follow: None,
            started: Instant::now(),
            joined: false,
            last_output: None,
            busy_since: Instant::now(),
            failed: 0,
            here: false,
            ask: None,
        }
    }
}

impl Track {
    /// Of an agent that reports there, whoever started it.
    pub fn of(events: PathBuf) -> Self {
        Self {
            follow: Some(Follow::new(events)),
            ..Self::default()
        }
    }

    fn begun(&mut self) {
        *self = Self {
            failed: self.failed,
            here: self.here,
            ask: self.ask.take(),
            ..Self::default()
        };
    }

    /// It was running before it was shown here.
    pub fn joined(&self) -> bool {
        self.joined
    }

    /// Whether it says itself what it does. Copilot may not be able to, so it has to be heard.
    pub fn reports(&self, info: &AgentInfo) -> bool {
        info.has_hooks() || self.follow.as_ref().is_some_and(|f| f.heard)
    }

    /// What it asks to be allowed, of all that is asked: the oldest.
    pub fn asks(&self, all: &[(Asked, Request)]) -> Option<Request> {
        crate::ask::of(all, self.follow.as_ref()?.path())
    }

    /// The files it changed, with the lines it added and removed.
    pub fn files(&self) -> &[(String, usize, usize)] {
        self.follow.as_ref().map_or(&[], |f| &f.files)
    }

    /// How many answers it gave, and the last one.
    pub fn answers(&self) -> (u64, &str) {
        let all = self.follow.as_ref().map(|f| &f.answers);
        all.map_or((0, ""), |a| (a.0, &a.1))
    }

    /// What you asked it for last, and when.
    pub fn request(&self) -> Option<&(String, u64)> {
        self.follow.as_ref()?.request.as_ref()
    }

    /// It has stopped, whatever its tests say.
    pub fn over(&self) -> bool {
        self.follow.as_ref().is_some_and(|f| f.over)
    }

    /// Its tests, and when it last changed something.
    pub fn did(&self) -> Did {
        self.follow.as_ref().map_or(Did::default(), |f| f.did)
    }

    /// A better name than the one it has: after its first request.
    pub fn name(&self, info: &AgentInfo) -> Option<&str> {
        let name = self.follow.as_ref()?.name.as_deref()?;
        names::stand_in(&info.program, &info.name).then_some(name)
    }

    /// Types this for the user when the agent is ready for it. It is not sent: the user reads
    /// it first.
    pub fn ask(&mut self, text: String) {
        self.ask = Some(text);
    }

    /// What there is to type now: it listens, and its terminal has come to rest.
    pub fn due(&mut self, info: &AgentInfo) -> Option<String> {
        self.ask.as_ref()?;
        // One that reports says when it has started, after questions like whom to trust.
        let listens = !self.reports(info) || self.follow.as_ref().is_some_and(|f| f.heard);
        let rests = self.last_output.is_some_and(|t| t.elapsed() > REST);
        let idle = matches!(info.status, AgentStatus::Idle | AgentStatus::Done);
        (listens && rests && idle).then(|| self.ask.take())?
    }

    /// Its terminal printed something.
    pub fn output(&mut self, info: &AgentInfo) -> Option<Change> {
        let now = Instant::now();
        if self.last_output.is_none_or(|t| now - t > BUSY) {
            self.busy_since = now;
        }
        self.last_output = Some(now);
        if self.reports(info) {
            return None;
        }
        let long = now - self.busy_since >= SUSTAINED;
        (long && info.status != AgentStatus::Working).then(|| Change::to(AgentStatus::Working))
    }

    /// Its terminal rang the bell.
    pub fn bell(&self, info: &AgentInfo) -> Option<Change> {
        (!self.reports(info)).then(|| Change::to(AgentStatus::NeedsYou))
    }

    /// What it did since the last look.
    pub fn look(&mut self, info: &AgentInfo, ended: bool) -> Vec<Change> {
        let news = self.follow.as_mut().map(Follow::news).unwrap_or_default();
        if ended {
            if info.status == AgentStatus::Exited {
                return Vec::new();
            }
            return vec![Change {
                session: news.into_iter().rev().find_map(|n| n.session),
                ..Change::to(AgentStatus::Exited)
            }];
        }
        if self.reports(info) {
            return news.into_iter().map(Change::from).collect();
        }
        let quiet = self.last_output.filter(|t| t.elapsed() > BUSY);
        let Some(last) = quiet.filter(|_| info.status == AgentStatus::Working) else {
            return Vec::new();
        };
        let worked = last - self.busy_since >= WORKED;
        vec![Change {
            detail: None,
            ..Change::to(if worked {
                AgentStatus::Done
            } else {
                AgentStatus::Idle
            })
        }]
    }

    /// Its keeper could not be started: it can run in the window instead. False if it was not
    /// just started, but got lost.
    pub fn stay_here(&mut self) -> bool {
        let fresh = !self.joined && !self.here && self.follow.as_ref().is_none_or(|f| !f.heard);
        self.here |= fresh;
        fresh
    }

    /// Copilot ended as soon as it started: its conversation cannot be continued, or it is too
    /// old for plugins. Whether to start it again, without the one, then without the other.
    pub fn try_again(&mut self, info: &mut AgentInfo) -> bool {
        let codex = matches!(&*info.program, "codex" | "kiro") && info.session.is_some();
        if !(info.program == "copilot" || codex)
            || self.joined
            || self.follow.as_ref().is_some_and(|f| f.heard)
            || self.failed > 1
            || self.started.elapsed() > AT_ONCE
        {
            return false;
        }
        self.failed += if info.session.take().is_some() { 1 } else { 2 };
        true
    }

    /// The user starts it again. It continues its conversation, unless it had ended within
    /// seconds (a conversation that cannot be continued): then it is new.
    pub fn again(&self, info: &mut AgentInfo) {
        if !self.joined && self.started.elapsed() < SOON {
            info.session = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::io::Write;

    fn host(dir: &Path) -> Host {
        Host {
            dir: Some(dir.join("run")),
            keepers: Some(Keepers::new(dir, "hefest".into())),
            state_dir: Some(dir.into()),
            hefest: "hefest".into(),
            ..Host::default()
        }
    }

    fn config() -> AgentsConfig {
        // Any program that is there.
        AgentsConfig {
            claude: std::env::current_exe().unwrap().display().to_string(),
            copilot: std::env::current_exe().unwrap().display().to_string(),
            ..AgentsConfig::default()
        }
    }

    #[test]
    fn an_agent_is_started_kept_joined_or_run_here() {
        let dir = tempfile::tempdir().unwrap();
        let (host, config) = (host(dir.path()), config());
        let with = With {
            id: 4,
            folder: dir.path(),
            config: &config,
            more: &[],
            brain: None,
        };
        let (mut info, mut track) = (
            AgentInfo::new("claude", "claude 1".into()),
            Track::default(),
        );
        let begin = host.begin(&mut info, &mut track, with).unwrap();
        let live = info.live.clone().unwrap();
        assert!(begin.open.is_some());

        // It runs: whoever has its id, or its conversation, joins it.
        let keepers = host.keepers.clone().unwrap();
        let _lock = crate::live::pretend(&keepers.folder(&live), "claude", "Mend it");
        let events = events(&keepers.folder(&live));
        let mut events = std::fs::File::create(events).unwrap();
        writeln!(
            events,
            r#"{{"hook_event_name":"Stop","session_id":"s","at":7}}"#
        )
        .unwrap();
        let again = |live: Option<String>, session: Option<&str>, since| {
            let mut info = AgentInfo::new("claude", "claude 9".into());
            (info.live, info.since) = (live, since);
            info.session = session.map(Into::into);
            let begin = host.begin(&mut info, &mut Track::default(), with).unwrap();
            (info, begin.spawn.program == Path::new(""))
        };
        let (joined, running) = again(Some(live.clone()), None, 7);
        assert!(running && joined.seen);
        assert_eq!((joined.name.as_str(), joined.since), ("Mend it", 7));
        assert_eq!(joined.status, AgentStatus::Done);
        let (joined, running) = again(None, Some("s"), 3);
        assert!(running && !joined.seen, "done since it was last looked at");
        assert_eq!(joined.live, Some(live.clone()));
        let (new, running) = again(None, Some("other"), 0);
        assert!(!running && new.live != Some(live));

        // Without a keeper it runs in the window.
        assert!(track.stay_here() && !track.stay_here());
        let begin = host.begin(&mut info, &mut track, with).unwrap();
        // The first one is running after all in this test.
        assert!(begin.open.is_some() && track.joined);
        (info.live, info.session) = (None, None);
        let begin = host.begin(&mut info, &mut track, with).unwrap();
        assert!(begin.open.is_none() && info.live.is_none());
        let own = begin.spawn.env.iter();
        let own = own.filter(|(k, _)| k == crate::hooks::EVENTS);
        let own: Vec<_> = own.map(|(_, v)| PathBuf::from(v)).collect();
        assert_eq!(own, [dir.path().join("run").join("4").join("events.jsonl")]);
    }

    #[test]
    fn copilot_is_tried_again_with_less() {
        let dir = tempfile::tempdir().unwrap();
        let (host, config) = (host(dir.path()), config());
        let with = With {
            id: 1,
            folder: dir.path(),
            config: &config,
            more: &[],
            brain: None,
        };
        let mut info = AgentInfo::new("copilot", "copilot 1".into());
        info.session = Some("gone".into());
        let mut track = Track::default();
        let args = |info: &mut AgentInfo, track: &mut Track| {
            let begin = host.begin(info, track, with).unwrap();
            begin.spawn.args.join(" ")
        };
        let first = args(&mut info, &mut track);
        assert!(first.contains("--resume=gone") && first.contains("--plugin-dir="));
        assert!(track.try_again(&mut info));
        let second = args(&mut info, &mut track);
        assert!(!second.contains("--resume") && second.contains("--plugin-dir="));
        assert!(track.try_again(&mut info));
        assert_eq!(args(&mut info, &mut track), "");
        assert!(!track.try_again(&mut info));
    }

    #[test]
    fn a_terminal_that_goes_quiet_after_work_is_done() {
        let mut info = AgentInfo::new("aider", "aider 1".into());
        let mut track = Track::default();
        assert_eq!(track.output(&info), None, "one key is typing");
        let ago = |s: f32| Instant::now() - Duration::from_secs_f32(s);
        track.busy_since = ago(5.0);
        assert_eq!(track.output(&info).unwrap().status, AgentStatus::Working);
        info.status = AgentStatus::Working;
        assert!(track.look(&info, false).is_empty());
        (track.busy_since, track.last_output) = (ago(7.0), Some(ago(2.0)));
        assert_eq!(track.look(&info, false)[0].status, AgentStatus::Done);
        (track.busy_since, track.last_output) = (ago(3.0), Some(ago(2.0)));
        assert_eq!(track.look(&info, false)[0].status, AgentStatus::Idle);
        assert_eq!(track.bell(&info).unwrap().status, AgentStatus::NeedsYou);
        assert_eq!(track.look(&info, true)[0].status, AgentStatus::Exited);
    }
}
