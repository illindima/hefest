//! Full-frame render cost for a busy layout. Run with `cargo bench -p hefest-tui-view`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use hefest_core::{Axis, Config, PaneKind};
use hefest_tui_state::{Action, AppState, Effect, Keymap, update};
use hefest_tui_view::{Glyphs, Panes, Theme, render};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn setup() -> (AppState, Panes) {
    let mut state = AppState::new(Config::default(), Keymap::defaults());
    let mut panes = Panes::from_state(&state);
    let actions = [
        Action::Split {
            axis: Axis::Horizontal,
            kind: PaneKind::Help,
        },
        Action::Split {
            axis: Axis::Vertical,
            kind: PaneKind::Scratch,
        },
        Action::FocusNext,
        Action::Split {
            axis: Axis::Vertical,
            kind: PaneKind::Scratch,
        },
    ];
    for a in actions {
        for fx in update(&mut state, a) {
            if let Effect::SpawnPane { id, kind } = fx {
                panes.spawn(id, kind);
            }
        }
    }
    (state, panes)
}

fn bench_render(c: &mut Criterion) {
    let theme = Theme::new(Default::default(), true);
    let glyphs = Glyphs::unicode();
    for (name, palette) in [
        ("render_4_panes_200x60", false),
        ("render_palette_200x60", true),
    ] {
        let (mut state, mut panes) = setup();
        if palette {
            update(&mut state, Action::OpenPalette);
        }
        let mut term = Terminal::new(TestBackend::new(200, 60)).unwrap_or_else(|e| match e {});
        c.bench_function(name, |b| {
            b.iter(|| {
                let _ = term.draw(|f| {
                    black_box(render(f, &state, &mut panes, &theme, &glyphs));
                });
            });
        });
    }
}

/// One full-screen editor on a highlighted ~10k-line Rust file, cursor mid-file.
fn bench_editor(c: &mut Criterion) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let theme = Theme::new(Default::default(), true);
    let glyphs = Glyphs::unicode();
    let mut state = AppState::new(Config::default(), Keymap::defaults());
    let mut panes = Panes::from_state(&state);
    let chunk = "pub fn add(a: i64, b: i64) -> i64 {\n    let s = \"sum\"; // note\n    a + b + 0x2a\n}\n\n";
    let src = chunk.repeat(2000);
    let Ok(mut doc) = hefest_editor::Document::from_bytes(
        hefest_editor::DocId(1),
        Some("big.rs".into()),
        src.as_bytes(),
    ) else {
        return;
    };
    if let Some((_, tree)) = hefest_editor::syntax::parse_now(hefest_editor::Lang::Rust, doc.text())
    {
        let v = doc.version();
        doc.install_tree(v, tree, Vec::new());
    }
    let doc = Rc::new(RefCell::new(doc));
    let fx = update(
        &mut state,
        Action::OpenFile {
            path: "big.rs".into(),
            line: Some(5000),
        },
    );
    for e in fx {
        match e {
            Effect::SpawnPane { id, kind } => panes.spawn(id, kind),
            Effect::DropPane(id) => panes.drop_pane(id),
            Effect::OpenInPane { pane, line, .. } => {
                if let Some(p) = panes.get_mut(pane) {
                    p.on_message(hefest_tui_view::PaneMsg::Doc {
                        doc: doc.clone(),
                        line,
                        col: 0,
                    });
                }
            }
            _ => {}
        }
    }
    let mut term = Terminal::new(TestBackend::new(200, 60)).unwrap_or_else(|e| match e {});
    c.bench_function("render_editor_highlighted_200x60", |b| {
        b.iter(|| {
            let _ = term.draw(|f| {
                black_box(render(f, &state, &mut panes, &theme, &glyphs));
            });
        });
    });
}

criterion_group!(benches, bench_render, bench_editor);
criterion_main!(benches);
