//! Agents that run in no window, and past conversations: looked at now and then, for all
//! windows together.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, BorrowAppContext, Global};
use hefest_agents::{Host, Keepers, Look, Watch, ask};
use hefest_core::model::agent::{AgentSaved, Background, Past};

use crate::asks;
use crate::board::AllRunning;
use crate::workspace::Workspace;

const LOOK: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Others {
    watch: Arc<Mutex<Watch>>,
    keepers: Option<Keepers>,
    running: Vec<Background>,
    past: Vec<Past>,
}

impl Global for Others {}

pub fn start(host: &Host, cx: &mut App) {
    let watch = Watch::new(host.keepers.clone(), host.history.clone());
    cx.set_global(Others {
        watch: Arc::new(Mutex::new(watch)),
        keepers: host.keepers.clone(),
        ..Others::default()
    });
    cx.spawn(async move |cx| {
        loop {
            cx.update(look).await;
            cx.background_executor().timer(LOOK).await;
        }
    })
    .detach();
}

/// Looks now, and tells the windows if there is something new.
pub fn look(cx: &mut App) -> gpui::Task<()> {
    let Some(watch) = cx.try_global::<Others>().map(|o| o.watch.clone()) else {
        return gpui::Task::ready(());
    };
    let look = cx
        .background_executor()
        .spawn(async move { watch.lock().map(|mut w| w.look()).unwrap_or_default() });
    cx.spawn(async move |cx| {
        let look = look.await;
        cx.update(|cx| tell(look, cx));
    })
}

fn tell(mut look: Look, cx: &mut App) {
    let asked = asks::look(true, cx);
    let Some(old) = cx.try_global::<Others>() else {
        return;
    };
    if let Some(keepers) = &old.keepers {
        for b in &mut look.running {
            b.request = ask::of(&asked, &keepers.events(&b.id));
        }
    }
    let settled = |b: &&Background| {
        let now = look.running.iter().find(|n| n.id == b.id);
        b.request.is_some() && now.is_none_or(|n| n.request.is_none())
    };
    for b in old.running.iter().filter(settled) {
        if cx.app_path().is_ok() {
            cx.dismiss_system_notification(&format!("live-{}", b.id))
                .detach();
        }
    }
    let shown = AllRunning::shown(cx);
    let new = |b: &&Background| {
        let before = old.running.iter().find(|o| o.id == b.id);
        b.needs_you() && before.is_some_and(|o| !o.needs_you()) && !shown.contains(&b.id)
    };
    let asking: Vec<Background> = look.running.iter().filter(new).cloned().collect();
    if old.running != look.running || look.past.is_some() {
        cx.update_global::<Others, _>(|o, _| {
            o.running = look.running;
            if let Some(past) = look.past {
                o.past = past;
            }
        });
    }
    let windows = || {
        let all = cx.windows().into_iter();
        all.filter_map(|w| w.downcast::<Workspace>())
            .collect::<Vec<_>>()
    };
    let windows = windows();
    if !look.renamed.is_empty() {
        for w in &windows {
            let _ = w.update(cx, |w, _, cx| w.agents_renamed(&look.renamed, cx));
        }
    }
    for b in asking {
        let what = match b.detail.trim() {
            "" => "needs you".to_string(),
            d => format!("needs you: {d}"),
        };
        let mut wanted = true;
        if let Some(w) = windows.first() {
            let text = format!("“{}” {what}", b.name);
            let _ = w.update(cx, |w, _, cx| {
                wanted = w.config.agents.notify;
                w.say(text, cx);
            });
        }
        if wanted && cx.active_window().is_none() && cx.app_path().is_ok() {
            let tag = format!("live-{}", b.id);
            let note = asks::notification(tag, &b.name, &what, b.request.as_ref());
            cx.show_system_notification(note);
        }
    }
}

/// The agents that run in no window.
pub fn background(cx: &App) -> Vec<Background> {
    let Some(others) = cx.try_global::<Others>() else {
        return Vec::new();
    };
    let shown = AllRunning::shown(cx);
    let running = others.running.iter();
    running
        .filter(|b| !shown.contains(&b.id))
        .cloned()
        .collect()
}

/// The conversations that are not going on now, the latest first.
pub fn past(cx: &App) -> Vec<Past> {
    let Some(others) = cx.try_global::<Others>() else {
        return Vec::new();
    };
    let mut open = AllRunning::sessions(cx);
    open.extend(others.running.iter().filter_map(|b| b.session.clone()));
    let past = others.past.iter();
    past.filter(|p| !open.contains(&p.session))
        .cloned()
        .collect()
}

/// Whatever changes here is drawn.
pub fn observe<T: 'static>(cx: &mut gpui::Context<T>) -> gpui::Subscription {
    cx.observe_global::<Others>(|_, cx| cx.notify())
}

/// A notification about one of them was clicked.
pub fn show(id: &str, cx: &mut App) {
    let running = background(cx);
    let Some(saved) = running.iter().find(|b| b.id == id).map(Background::saved) else {
        return;
    };
    open(saved, cx);
}

fn open(saved: AgentSaved, cx: &mut App) {
    cx.activate(true);
    let all = cx.windows().into_iter();
    let mut all = all.filter_map(|w| w.downcast::<Workspace>());
    let Some(w) = all.next() else { return };
    let _ = w.update(cx, |w, window, cx| {
        window.activate_window();
        w.go_to_agent(saved, window, cx);
    });
}
