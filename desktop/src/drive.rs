//! Drives the real window from a script and saves pictures of it (`--features drive`).
//!
//! One step a line: `key cmd-p`, `type text`, `click x y [count]`, `jump x y` (⌘ held), `menu x y`
//! (right click), `hover x y`, `link x y` (the same, ⌘ held), `drag x y x y`, `hold x y x y` (a drag not let go),
//! `shift` (twice), `scroll x y dy`, `zoom x y dy` (the same, ⌘ held), `wait ms`, `shot file.png`,
//! `sharp file` (twice as sharp, in quarters: `file-0.png` to `file-3.png`), `frames n` (redraw n times and print how
//! long each took), `expect text` (in the terminal), `open folder` (in a new window),
//! `window n` (the next steps go to it), `yes` (to every question from here on), `quit`.
//!
//! To measure: `watch` (from here on, how long the window could do nothing), `stall name` (print the longest of
//! that, and begin anew), `ready [again]` (wait for the files and git, and print how long they took), `session folder`
//! (go there as a click on that folder does).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, AsyncApp, Div, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent, Styled, Window, point,
    px, relative,
};

/// The window the steps go to, by the order they were opened.
static FRONT: AtomicUsize = AtomicUsize::new(0);

fn front() -> usize {
    FRONT.load(Ordering::Relaxed)
}

/// The quarter of the window that is drawn at its top left: a picture has the size of the screen's
/// pixels, so one that is twice as sharp is taken in four.
static PART: AtomicUsize = AtomicUsize::new(0);

pub fn shifted(all: Div) -> Div {
    let part = PART.load(Ordering::Relaxed);
    all.relative()
        .left(relative(-0.5 * (part % 2) as f32))
        .top(relative(-0.5 * (part / 2) as f32))
}

/// Questions are answered with yes after the step `yes`, and printed.
static YES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn says_yes(question: &str, detail: &str) -> bool {
    println!("asked: {question} | {detail}");
    YES.load(Ordering::Relaxed)
}

/// When the program began, or nearly.
static BEGUN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// The longest time in which the window could not do anything, in milliseconds.
static STALL: AtomicUsize = AtomicUsize::new(0);

fn begun() -> Instant {
    *BEGUN.get_or_init(Instant::now)
}

fn watch(cx: &mut AsyncApp) {
    const TICK: Duration = Duration::from_millis(4);
    cx.spawn(async move |cx| {
        loop {
            let from = Instant::now();
            cx.background_executor().timer(TICK).await;
            let late = from.elapsed().saturating_sub(TICK).as_millis() as usize;
            STALL.fetch_max(late, Ordering::Relaxed);
        }
    })
    .detach();
}

pub fn start(cx: &mut App) {
    begun();
    let Some(path) = std::env::var_os("HEFEST_DRIVE") else {
        return;
    };
    let script = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => panic!("cannot read the script: {e}"),
    };
    cx.spawn(async move |cx| {
        wait(cx, 700).await;
        for line in script.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Err(e) = step(line, cx).await {
                eprintln!("FAILED {line}: {e}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn on_window<R>(
    cx: &mut AsyncApp,
    f: impl FnOnce(&mut Window, &mut App) -> R,
) -> Result<R, String> {
    cx.update(|cx| {
        let window = cx.windows().get(front()).copied().ok_or("no window")?;
        window
            .update(cx, |_, window, cx| f(window, cx))
            .map_err(|e| e.to_string())
    })
}

pub async fn step(line: &str, cx: &mut AsyncApp) -> Result<(), String> {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let nums: Vec<f32> = rest
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    let at = |i: usize| point(px(nums[i]), px(nums[i + 1]));
    let down = |i: usize, clicks: usize| {
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: at(i),
            click_count: clicks,
            ..Default::default()
        })
    };
    let up = |i: usize, clicks: usize| {
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: at(i),
            click_count: clicks,
            ..Default::default()
        })
    };
    let to = |i: usize, held: bool| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at(i),
            pressed_button: held.then_some(MouseButton::Left),
            modifiers: Modifiers::default(),
        })
    };
    let mut events = Vec::new();
    match verb {
        "key" => {
            let key = Keystroke::parse(rest.to_string().leak()).map_err(|e| e.to_string())?;
            on_window(cx, |w, cx| w.dispatch_keystroke(key, cx))?;
        }
        "type" => {
            for c in rest.chars() {
                let key = Keystroke {
                    key: c.to_lowercase().to_string(),
                    key_char: Some(c.to_string()),
                    modifiers: Modifiers::default(),
                };
                on_window(cx, |w, cx| w.dispatch_keystroke(key, cx))?;
            }
        }
        "click" => {
            let clicks = nums.get(2).map_or(1, |n| *n as usize);
            events = vec![to(0, false), down(0, clicks), up(0, clicks)];
        }
        "jump" => {
            events = vec![to(0, false), down(0, 1), up(0, 1)];
            let m = on_window(cx, |_, cx| Modifiers::secondary_key(cx))?;
            for e in &mut events {
                match e {
                    PlatformInput::MouseMove(e) => e.modifiers = m,
                    PlatformInput::MouseDown(e) => e.modifiers = m,
                    PlatformInput::MouseUp(e) => e.modifiers = m,
                    _ => {}
                }
            }
        }
        "menu" => {
            let mut e = down(0, 1);
            if let PlatformInput::MouseDown(e) = &mut e {
                e.button = MouseButton::Right;
            }
            events = vec![to(0, false), e];
        }
        "shift" => {
            for shift in [true, false, true, false] {
                let modifiers = Modifiers {
                    shift,
                    ..Default::default()
                };
                events.push(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers,
                    capslock: Default::default(),
                }));
            }
        }
        "hover" => events.push(to(0, false)),
        "link" => {
            let held = on_window(cx, |_, cx| Modifiers::secondary_key(cx))?;
            events.push(PlatformInput::MouseMove(MouseMoveEvent {
                position: at(0),
                pressed_button: None,
                modifiers: held,
            }));
        }
        // Held at the end, to see where it would drop.
        "hold" => events = vec![to(0, false), down(0, 1), to(2, true), to(2, true)],
        "drag" => {
            // In steps with pictures between them, as from a hand.
            let steps = [0.01, 0.02, 0.3, 0.7, 1., 1.].map(|part| {
                let position = at(0) + (at(2) - at(0)) * part;
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                })
            });
            let all = [to(0, false), down(0, 1)].into_iter().chain(steps);
            for e in all.chain([up(2, 1)]) {
                on_window(cx, |w, cx| w.dispatch_event(e, cx))?;
                redraw(cx)?;
            }
        }
        "scroll" | "zoom" => events.push(PlatformInput::Scroll(ScrollEvent {
            position: at(0),
            delta: ScrollDelta::Pixels(point(px(0.), px(nums[2]))),
            modifiers: match verb {
                "zoom" => on_window(cx, |_, cx| Modifiers::secondary_key(cx))?,
                _ => Modifiers::default(),
            },
            ..Default::default()
        })),
        "wait" => wait(cx, nums[0] as u64).await,
        "shot" => {
            wait(cx, 120).await;
            redraw(cx)?;
            let path = rest.to_string();
            on_window(cx, |w, _| {
                let image = w.render_to_image().map_err(|e| e.to_string())?;
                image.save(path).map_err(|e| e.to_string())
            })??;
        }
        "sharp" => {
            wait(cx, 120).await;
            for part in 0..4 {
                PART.store(part, Ordering::Relaxed);
                on_window(cx, |w, cx| {
                    w.set_scale_factor(2.);
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().map_err(|e| e.to_string())?;
                    image
                        .save(format!("{rest}-{part}.png"))
                        .map_err(|e| e.to_string())
                })??;
            }
            PART.store(0, Ordering::Relaxed);
            on_window(cx, |w, _| w.set_scale_factor(1.))?;
        }
        "frames" => {
            let n = nums[0] as usize;
            let mut times = on_window(cx, |w, cx| {
                (0..n)
                    .map(|_| {
                        w.refresh();
                        let t = Instant::now();
                        w.draw(cx).clear(cx);
                        t.elapsed()
                    })
                    .collect::<Vec<_>>()
            })?;
            times.sort_unstable();
            println!(
                "{n} frames: median {:?}, slowest {:?}",
                times[n / 2],
                times[n - 1]
            );
        }
        // From here on, how long the window ever kept somebody waiting; then says it.
        "watch" => watch(cx),
        "stall" => println!(
            "{rest}: the longest wait was {} ms, at {} ms",
            STALL.swap(0, Ordering::Relaxed),
            begun().elapsed().as_millis()
        ),
        // Until the files and what git says of them are there.
        "ready" => {
            let asked = begun().elapsed();
            let (mut files, mut git) = (None, None);
            while files.is_none() || git.is_none() {
                let (n, status) = cx.update(|cx| {
                    let window = cx.windows().get(front()).copied();
                    let all = window.map(|w| crate::workspace::sessions::in_window(w, cx));
                    let view = all.into_iter().flatten().find(|v| !v.read(cx).behind);
                    view.map_or((0, false), |v| v.read(cx).known())
                });
                let now = (begun().elapsed()
                    - if rest.is_empty() {
                        Duration::ZERO
                    } else {
                        asked
                    })
                .as_millis();
                if n > 0 {
                    files.get_or_insert((n, now));
                }
                if status {
                    git.get_or_insert(now);
                }
                if begun().elapsed() > asked + Duration::from_secs(50) {
                    return Err(format!("not ready: {files:?} files, git {git:?}"));
                }
                wait(cx, 5).await;
            }
            println!("ready {rest}: (files, ms) {files:?}, git ms {git:?}");
        }
        // What a click on a folder does: a worktree gets a session of its own.
        "session" => {
            let path = std::path::PathBuf::from(rest);
            cx.update(|cx| {
                let window = cx.windows().get(front()).copied()?;
                let mut all = crate::workspace::sessions::in_window(window, cx).into_iter();
                let view = all.find(|v| !v.read(cx).behind)?;
                window
                    .update(cx, |_, w, cx| view.update(cx, |v, cx| v.open(&path, w, cx)))
                    .ok()
            });
            wait(cx, 500).await;
        }
        "open" => {
            let path = std::path::PathBuf::from(rest);
            cx.update(|cx| crate::open_window(Some(path), cx));
            wait(cx, 700).await;
        }
        "yes" => YES.store(true, Ordering::Relaxed),
        "window" => FRONT.store(nums[0] as usize, Ordering::Relaxed),
        "expect" => {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                let found = cx.update(|cx| {
                    let window = cx.windows().get(front()).copied()?;
                    let mut all = crate::workspace::sessions::in_window(window, cx).into_iter();
                    let view = all.find(|v| !v.read(cx).behind)?;
                    let screen = view.read(cx).screen(cx);
                    Some(screen.contains(rest))
                });
                if found == Some(true) {
                    break;
                }
                if Instant::now() > deadline {
                    return Err("not on the terminal's screen".into());
                }
                wait(cx, 50).await;
                redraw(cx)?;
            }
        }
        _ => return Err("unknown step".into()),
    }
    for e in events {
        on_window(cx, |w, cx| w.dispatch_event(e, cx))?;
        redraw(cx)?;
    }
    redraw(cx)
}

/// macOS stops asking a covered window for frames, and this one usually is covered.
fn redraw(cx: &mut AsyncApp) -> Result<(), String> {
    on_window(cx, |w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    })
}
