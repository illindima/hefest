//! The tests of specs, and what is known of each: one after the other, for whichever spec.

use super::*;
use hefest_agents::specs::gist;
use hefest_sys::now;

use crate::agents::result::own_folder;
use crate::base::ui::program_name;
use crate::views::spec::Known;

/// Commands that are shown at once to be allowed: more would not be read.
const AT_ONCE: usize = 8;

fn busy(a: &&Agent) -> bool {
    matches!(a.info.status, AgentStatus::Working | AgentStatus::NeedsYou) && !a.over()
}

impl Workspace {
    // ---- what is known ---------------------------------------------------------------------

    /// Tells each page what its agents and its tests did, and runs those again that may.
    pub fn know_specs(&mut self, cx: &mut Context<Self>) {
        let edited = self.team().iter().map(|a| a.did().edited).max();
        self.specs.edited = self.specs.edited.max(edited.unwrap_or(0));
        self.find_wanted(cx);
        let views: Vec<Entity<SpecView>> = self.specs.views().cloned().collect();
        for view in views {
            self.know_spec(&view, cx);
        }
    }

    fn know_spec(&mut self, view: &Entity<SpecView>, cx: &mut Context<Self>) {
        let all_busy = self.team().iter().copied().filter(busy).count();
        let v = view.read(cx);
        let (rel, points) = (v.rel.clone(), v.page.spec.points());
        let code: Vec<String> = points.iter().flat_map(|p| p.code.clone()).collect();
        let around = self.around(&rel, &code);
        let at_work = around.iter().copied().filter(busy).count();
        let asks = |a: &&&Agent| a.info.status == AgentStatus::NeedsYou;
        let asking = around.iter().filter(asks).count();
        let last = around.iter().map(|a| a.did().edited).max().unwrap_or(0);
        let writer = self.writer_of(&rel);
        let own = writer.is_some_and(|a| busy(&a));
        let who = writer.map(|a| program_name(&a.info.program));
        let Some(o) = self.specs.open.iter().find(|o| o.view == *view) else {
            return;
        };
        let (edited, queued) = (o.edited.max(last), o.next.is_some());
        let built = v.page.built();
        let mark = |p: &spec::Point| self.point_mark(p, &v.notes, built, at_work, edited);
        let tests = v.page.spec.tests();
        let running = self.specs.running.as_ref().filter(|r| r.rel == rel);
        let known = Known {
            marks: points.iter().map(mark).collect(),
            who,
            at_work,
            asking,
            own,
            others: all_busy - at_work,
            running: running.map(|r| (r.of - r.left.len(), r.of)),
            queued,
            unread: tests
                .iter()
                .filter(|t| self.specs.unread.contains(*t))
                .count(),
        };
        let idle = running.is_none() && !queued;
        let ready = !tests.is_empty() && known.unread == 0 && idle && at_work == 0;
        // While others work elsewhere only what matters to it counts. Once all are quiet its tests
        // run again, as one never knows.
        let since = match known.others {
            0 => edited.max(self.specs.edited),
            _ => edited,
        };
        view.update(cx, |v, cx| v.know(known, cx));
        // By themselves only after an agent has changed something.
        let due = |t: &String| !matches!(self.specs.ran.get(t), Some((_, at)) if *at >= since);
        let due: Vec<String> = tests.iter().filter(|t| due(t)).cloned().collect();
        let trusted = self.root.as_ref().is_some_and(|r| self.trusts.yes(r));
        let Some(o) = self.specs.of(view) else { return };
        o.edited = edited;
        let state = (since, tests);
        if ready && since > 0 && o.tried != state {
            o.tried = state;
            if trusted && !due.is_empty() {
                self.run_spec_tests(view, due, false, cx);
            }
        }
    }

    fn point_mark(
        &self,
        p: &spec::Point,
        notes: &Notes,
        built: bool,
        at_work: usize,
        edited: u64,
    ) -> Mark {
        let s = &self.specs;
        let Some(test) = &p.test else {
            return match notes.seen.get(&p.text) {
                Some(at) if *at >= edited => Mark::Seen,
                Some(_) if at_work == 0 => Mark::SeenBefore,
                None if built && at_work == 0 => Mark::Unshown,
                _ => Mark::Open,
            };
        };
        if s.running.as_ref().is_some_and(|r| r.test == *test) {
            return Mark::Runs;
        }
        match s.ran.get(test) {
            Some((_, at)) if *at < edited => Mark::Waits { old: true },
            Some((Ran::Passed, _)) => Mark::Proven,
            Some((Ran::Failed(said), _)) => Mark::Failed(gist(said), said.clone()),
            _ if at_work > 0 => Mark::Open,
            _ => Mark::Waits { old: false },
        }
    }

    // ---- running them ----------------------------------------------------------------------

    /// Those of one spec, whether they run or wait.
    pub(super) fn end_tests_of(&mut self, rel: &str, cx: &mut Context<Self>) {
        for o in &mut self.specs.open {
            o.next.take_if(|_| o.view.read(cx).rel == rel);
        }
        // Those of the next spec begin once it has really ended.
        if self.specs.running.as_ref().is_some_and(|r| r.rel == rel) {
            self.specs.stop.store(true, Ordering::Relaxed);
        }
        self.know_specs(cx);
    }

    /// Runs all of them because the user asks for it. Commands that are new are shown first.
    pub(super) fn test_spec(
        &mut self,
        view: &Entity<SpecView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if !self.trusts.yes(&root) {
            return self.ask_trust(root, window, cx);
        }
        let tests = view.read(cx).page.spec.tests();
        let mut new: Vec<String> = tests.clone();
        new.retain(|t| self.specs.unread.contains(t));
        let more = new.len().saturating_sub(AT_ONCE);
        new.truncate(AT_ONCE);
        if new.is_empty() {
            return self.run_spec_tests(view, tests, true, cx);
        }
        let mut detail = new.join("\n\n");
        detail.push_str("\n\nAn agent wrote these commands. They can do anything you can.");
        if more > 0 {
            detail.push_str(&format!(" {more} more are shown after these."));
        }
        let question = match new.len() {
            1 => "Let Hefest run this test?".to_string(),
            n => format!("Let Hefest run these {n} tests?"),
        };
        let view = view.clone();
        self.confirm(
            &question,
            &detail,
            "Allow and Run",
            move |this, window, cx| {
                let Some(data) = this.agents.data_dir() else {
                    return;
                };
                match specs::allow(&data, &root, &new) {
                    Err(e) => this.warn(format!("Not kept: {e}"), cx),
                    Ok(()) => {
                        this.specs.unread.retain(|t| !new.contains(t));
                        this.test_spec(&view, window, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    /// Now, or after those of another spec.
    fn run_spec_tests(
        &mut self,
        view: &Entity<SpecView>,
        tests: Vec<String>,
        asked: bool,
        cx: &mut Context<Self>,
    ) {
        if tests.is_empty() {
            return;
        }
        let rel = view.read(cx).rel.clone();
        if self.specs.running.as_ref().is_some_and(|r| r.rel == rel) {
            return;
        }
        if let Some(o) = self.specs.of(view) {
            o.next = Some((tests, asked));
        }
        self.run_next_tests(cx);
        self.know_specs(cx);
    }

    /// Those that wait, if nothing runs.
    fn run_next_tests(&mut self, cx: &mut Context<Self>) {
        if self.specs.running.is_some() {
            return;
        }
        let mut open = self.specs.open.iter_mut();
        let next = open.find_map(|o| Some((o.view.read(cx).rel.clone(), o.next.take()?)));
        let Some((rel, (mut left, asked))) = next else {
            return;
        };
        let of = left.len();
        self.specs.stop = Arc::new(AtomicBool::new(false));
        self.specs.running = Some(Running {
            rel,
            test: left.remove(0),
            left,
            of,
            asked,
        });
        self.run_spec_test(cx);
    }

    /// The one that is next.
    fn run_spec_test(&mut self, cx: &mut Context<Self>) {
        let place = self.root.clone().zip(self.agents.data_dir());
        let Some(((root, data), state)) = place.zip(self.agents.state_dir()) else {
            self.specs.running = None;
            return;
        };
        let Some(test) = self.specs.running.as_ref().map(|r| r.test.clone()) else {
            return;
        };
        let (stop, since) = (self.specs.stop.clone(), now());
        let (own, mine) = (own_folder(state, &root), stop.clone());
        let command = test.clone();
        self.job(
            move || {
                specs::run(&data, &root, &own, &command, || {
                    stop.load(Ordering::Relaxed)
                })
            },
            move |this, ran, window, cx| {
                if !Arc::ptr_eq(&mine, &this.specs.stop) {
                    return;
                }
                let mut asked = false;
                match ran {
                    _ if mine.load(Ordering::Relaxed) => this.specs.running = None,
                    Ran::Passed | Ran::Failed(_) => {
                        this.specs.ran.insert(test, (ran, since));
                        let run = this.specs.running.take().filter(|r| !r.left.is_empty());
                        if let Some(mut run) = run {
                            run.test = run.left.remove(0);
                            this.specs.running = Some(run);
                            this.run_spec_test(cx);
                        }
                    }
                    Ran::NotAllowed => {
                        this.specs.unread.insert(test);
                        this.specs.running = None;
                    }
                    Ran::NotTrusted => {
                        asked = this.specs.running.take().is_some_and(|r| r.asked);
                    }
                    Ran::Stopped => this.specs.running = None,
                }
                if let Some(root) = this.root.clone().filter(|_| asked) {
                    this.ask_trust(root, window, cx);
                }
                this.run_next_tests(cx);
                this.know_specs(cx);
            },
            cx,
        );
    }
}
