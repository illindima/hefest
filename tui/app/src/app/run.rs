//! The event loop: input, worker messages and timers in; frames out, only when dirty.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::Event;
use futures::{Stream, StreamExt};
use hefest_tui_state::Action;
use ratatui::Terminal;
use ratatui::backend::Backend;
use tokio::time::sleep_until;

use super::App;

/// Options for [`run_loop`].
#[derive(Debug, Clone, Copy)]
pub struct LoopOptions {
    /// Minimum time between frames (1 / max_fps).
    pub frame_interval: Duration,
    /// Exit right after the first frame (startup probe).
    pub exit_after_first_frame: bool,
}

/// Runs until the user quits or the event stream ends.
///
/// - Renders only when something changed (dirty flag), so an idle app sleeps on its event
///   sources and uses no CPU.
/// - Caps the frame rate at `frame_interval`, which also coalesces bursts (key repeat,
///   paste, resize storms): the first event after idle draws immediately, later ones in
///   the same interval share one frame.
pub async fn run_loop<B, S>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    mut events: S,
    opts: LoopOptions,
) -> anyhow::Result<()>
where
    B: Backend,
    B::Error: std::error::Error + Send + Sync + 'static,
    S: Stream<Item = io::Result<Event>> + Unpin,
{
    let mut dirty = true;
    let mut last_draw: Option<Instant> = None;

    loop {
        if app.state.quit {
            return Ok(());
        }
        let now = Instant::now();
        let next_frame = last_draw.map(|t| t + opts.frame_interval);
        if dirty && next_frame.is_none_or(|t| now >= t) {
            app.draw(terminal)?;
            last_draw = Some(now);
            dirty = false;
            if opts.exit_after_first_frame {
                return Ok(());
            }
        }

        // Wake for: the next allowed frame (if dirty), or the status-clear timer.
        let deadline = [
            dirty.then_some(next_frame).flatten(),
            app.status_deadline.map(|(t, _)| t),
            app.sessions.next_autosave,
            app.agents.next_poll,
            app.agents.next_look,
            app.trees.next_look,
            app.tickets.next_look,
            app.rest.map(|r| r.0),
        ]
        .into_iter()
        .flatten()
        .min();
        let timer = async {
            match deadline {
                Some(t) => sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };

        tokio::select! {
            event = events.next() => {
                let Some(event) = event else { return Ok(()) };
                // Bursts are coalesced by the frame cap: events arriving within one frame
                // interval are all handled before the next draw.
                //
                // Do NOT drain with `events.next().now_or_never()`: crossterm's EventStream
                // hands the waker of a pending poll to a background thread and ignores new
                // wakers until that thread fires. A no-op waker from `now_or_never` would be
                // the one kept, and the loop would never wake again.
                dirty |= handle_event(app, event?);
            }
            Some(action) = app.rx.recv() => {
                app.dispatch(action);
                dirty = true;
            }
            Some(msg) = app.msg_rx.recv() => {
                dirty |= app.on_msg(msg);
            }
            () = timer => {
                if app.sessions.next_autosave.is_some_and(|t| Instant::now() >= t) {
                    app.autosave();
                }
                if app.agents.next_poll.is_some_and(|t| Instant::now() >= t) {
                    dirty |= app.poll_agents();
                }
                if app.agents.next_look.is_some_and(|t| Instant::now() >= t) {
                    app.look_at_others();
                }
                if app.trees.next_look.is_some_and(|t| Instant::now() >= t) {
                    app.look_at_trees_again();
                }
                if app.tickets.next_look.is_some_and(|t| Instant::now() >= t) {
                    app.look_at_tickets();
                }
                if app.rest.is_some_and(|r| Instant::now() >= r.0) {
                    dirty |= app.pointer_rests();
                }
                if let Some((t, seq)) = app.status_deadline
                    && Instant::now() >= t
                {
                    app.status_deadline = None;
                    app.dispatch(Action::ClearStatus(seq));
                    dirty = true;
                }
            }
        }
    }
}

fn handle_event(app: &mut App, event: Event) -> bool {
    match hefest_sys::input::translate(event) {
        Some(input) => app.on_input(input),
        None => false,
    }
}

impl App {
    pub fn draw<B: Backend>(&mut self, terminal: &mut Terminal<B>) -> anyhow::Result<()>
    where
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        let Self {
            state,
            panes,
            theme,
            glyphs,
            layout,
            finder,
            find,
            ..
        } = self;
        let overlay = match (find, finder) {
            (Some(f), _) => hefest_tui_view::Overlay::Find(f),
            (None, Some(f)) => hefest_tui_view::Overlay::Finder(f),
            (None, None) => hefest_tui_view::Overlay::None,
        };
        terminal.draw(|frame| {
            *layout = hefest_tui_view::render_with(frame, state, panes, theme, glyphs, overlay);
        })?;
        // What was just drawn may miss a page.
        self.tend_previews();
        Ok(())
    }
}
