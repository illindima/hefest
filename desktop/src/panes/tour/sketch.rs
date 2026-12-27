//! The small pictures of the tour, drawn in the colors of the theme. Nothing in them is real, and
//! nothing moves.

use gpui::{AnyElement, Context, Div, Hsla, div, prelude::*, px, relative};
use hefest_core::config::ThemeName;
use hefest_core::config::desktop::{AppLayout, DesktopTheme};

use crate::base::sizes::ROUND;
use crate::base::theme::Theme;
use crate::base::ui::{icon, swatch};
use crate::workspace::Workspace;

type Cx<'a> = Context<'a, Workspace>;

/// Side by side, as high as there is room.
fn row() -> Div {
    div().flex().flex_1().size_full().min_w_0().gap(px(10.))
}

fn column() -> Div {
    div().flex().flex_col().flex_1().min_w_0().gap(px(10.))
}

fn plate(t: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(ROUND))
        .border_1()
        .border_color(t.line)
        .bg(t.plate)
}

/// Words nobody has to read.
fn bar(part: f32, color: Hsla) -> Div {
    div()
        .h(px(4.))
        .w(relative(part))
        .rounded(px(2.))
        .bg(color.opacity(0.45))
}

fn line(image: &'static str, color: Hsla, text: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .child(icon(image, color))
        .child(div().min_w_0().truncate().child(text))
}

fn press(text: &'static str, main: bool, t: Theme) -> Div {
    div()
        .px(px(8.))
        .rounded(px(4.))
        .border_1()
        .border_color(if main { t.accent } else { t.edge })
        .when(main, |d| d.bg(t.accent).text_color(t.on_accent))
        .child(text)
}

fn pane(image: &'static str, color: Hsla, name: &'static str, bars: &[f32], t: Theme) -> Div {
    plate(t)
        .gap(px(7.))
        .p(px(9.))
        .child(line(image, color, name))
        .children(bars.iter().map(|b| bar(*b, t.faint)))
}

pub fn agents(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    row()
        .child(
            column()
                .child(pane(
                    "working",
                    t.ember,
                    "Claude writes the discount",
                    &[0.8, 0.55, 0.7],
                    t,
                ))
                .child(pane("done", t.added, "Codex is done", &[0.5, 0.75], t)),
        )
        .child(
            column()
                .child(
                    pane("asking", t.modified, "Claude asks you", &[0.65], t)
                        .bg(t.ask)
                        .text_color(t.ask_text)
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(press("Allow once", true, t))
                                .child(press("No", false, t)),
                        ),
                )
                .child(pane(
                    "working",
                    t.ember,
                    "Copilot reads",
                    &[0.7, 0.4, 0.6],
                    t,
                )),
        )
        .into_any_element()
}

pub fn worktrees(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let card = |name, added, removed, image, color, state| {
        plate(t)
            .gap(px(8.))
            .p(px(11.))
            .child(line("branch", t.dim, name).text_color(t.text))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().text_color(t.added).child(added))
                    .child(div().text_color(t.removed).child(removed)),
            )
            .child(bar(0.8, t.faint))
            .child(bar(0.55, t.faint))
            .child(div().flex_1())
            .child(line(image, color, state).text_color(t.dim))
    };
    row()
        .child(card("discounts", "+42", "−7", "check", t.added, "Merges"))
        .child(card(
            "retry-login",
            "+18",
            "−3",
            "warning",
            t.modified,
            "Conflict",
        ))
        .child(card(
            "round-prices",
            "+9",
            "−9",
            "working",
            t.ember,
            "Codex works",
        ))
        .into_any_element()
}

pub fn asks(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let question = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .w(px(340.))
        .max_w_full()
        .p(px(14.))
        .rounded(px(10.))
        .border_1()
        .border_color(t.ask_line)
        .bg(t.ask)
        .text_color(t.ask_text)
        .shadow_lg()
        .child(line("asking", t.modified, "Claude asks in retry-login"))
        .child(
            div()
                .px(px(8.))
                .py(px(5.))
                .rounded(px(4.))
                .bg(t.plate)
                .text_color(t.text)
                .font_family(t.size.mono)
                .child("npm test -- login"),
        )
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(press("Allow once", true, t))
                .child(press("No", false, t)),
        );
    div()
        .relative()
        .size_full()
        .child(
            row()
                .opacity(0.5)
                .child(pane("working", t.ember, "Codex", &[0.8, 0.5, 0.7, 0.6], t))
                .child(pane(
                    "working",
                    t.ember,
                    "Copilot",
                    &[0.5, 0.8, 0.4, 0.7],
                    t,
                )),
        )
        .child(
            div()
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .flex()
                .items_center()
                .justify_center()
                .child(question),
        )
        .into_any_element()
}

pub fn spec(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let strong = |text| div().font_weight(gpui::FontWeight::SEMIBOLD).child(text);
    let answer = div()
        .flex()
        .gap(px(6.))
        .children([press("The team", true, t), press("Everybody", false, t)]);
    row()
        .child(
            plate(t)
                .gap(px(8.))
                .p(px(12.))
                .child(strong("Urgent orders"))
                .child(line("done", t.added, "An order can be marked as urgent"))
                .child(line("done", t.added, "It is packed before all others"))
                .child(line("todo", t.dim, "The customer is told when it leaves"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .bg(t.ask)
                        .text_color(t.ask_text)
                        .child(line("asking", t.ask_text, "Who may mark one?"))
                        .child(answer),
                ),
        )
        .into_any_element()
}

pub fn result(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let file = |name, added, by| {
        line("file-code", t.dim, name)
            .child(div().flex_none().text_color(t.added).child(added))
            .child(div().flex_1())
            .child(div().flex_none().text_color(t.faint).child(by))
    };
    let point = |text| {
        div()
            .flex()
            .gap(px(6.))
            .child(div().text_color(t.faint).child("•"))
            .child(div().min_w_0().truncate().child(text))
    };
    let strong = |text| div().font_weight(gpui::FontWeight::SEMIBOLD).child(text);
    row()
        .child(
            plate(t)
                .gap(px(6.))
                .p(px(12.))
                .child(strong("They answered"))
                .child(point("A discount never goes below zero"))
                .child(point("The total is rounded once"))
                .child(point("14 tests cover the cart"))
                .child(div().flex_1())
                .child(line("done", t.added, "The tests pass")),
        )
        .child(
            plate(t)
                .gap(px(8.))
                .p(px(12.))
                .child(strong("3 files"))
                .child(file("cart.ts", "+31", "Claude"))
                .child(file("discount.ts", "+18", "Claude"))
                .child(file("cart.test.ts", "+44", "Codex"))
                .child(div().flex_1())
                .child(div().flex().child(press("Accept…", true, t))),
        )
        .into_any_element()
}

pub fn modes(w: &Workspace, t: Theme, cx: &mut Cx) -> AnyElement {
    let now = w.config.desktop.layout;
    let part = |color: Hsla| div().rounded(px(3.)).bg(color);
    let quiet = t.text.opacity(0.12);
    let live = t.ember.opacity(0.7);
    let one = |to: AppLayout| {
        let work = match to {
            AppLayout::Solo => div()
                .flex()
                .size_full()
                .gap(px(4.))
                .child(part(quiet).w(relative(0.25)).h_full())
                .child(part(quiet).flex_1().h_full()),
            AppLayout::Parallel => div()
                .flex()
                .flex_col()
                .size_full()
                .gap(px(4.))
                .child(part(quiet).flex_1())
                .child(
                    div()
                        .flex()
                        .h(px(24.))
                        .gap(px(4.))
                        .child(part(live).flex_1())
                        .children([(); 2].map(|()| part(quiet).flex_1())),
                ),
            AppLayout::Crew => div()
                .flex()
                .flex_col()
                .size_full()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .gap(px(4.))
                        .children([live, quiet, quiet].map(|c| part(c).flex_1().h_full())),
                )
                .child(part(quiet).h(px(14.))),
        };
        let on = to == now;
        div()
            .id(to.title())
            .debug_selector(move || format!("tour-mode-{}", to.title()))
            .flex()
            .flex_col()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .gap(px(8.))
            .child(
                plate(t)
                    .p(px(8.))
                    .border_color(if on { t.accent } else { t.line })
                    .hover(|d| d.border_color(t.accent))
                    .child(work),
            )
            .child(
                div()
                    .text_center()
                    .text_color(if on { t.text } else { t.dim })
                    .child(to.title()),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.set_layout(to, window, cx)))
    };
    row().children(AppLayout::ALL.map(one)).into_any_element()
}

pub fn review(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let code = |text: &'static str, back: Option<Hsla>| {
        div()
            .px(px(8.))
            .py(px(1.))
            .truncate()
            .when_some(back, |d, b| d.bg(b.opacity(0.16)))
            .child(text)
    };
    let side = || plate(t).py(px(8.)).font_family(t.size.mono);
    let (old, new) = (Some(t.removed), Some(t.added));
    div()
        .relative()
        .size_full()
        .child(
            row()
                .child(
                    side()
                        .child(code("let sum = 0;", None))
                        .child(code("sum -= discount;", None))
                        .child(code("return sum;", old)),
                )
                .child(
                    side()
                        .child(code("let sum = 0;", None))
                        .child(code("sum -= discount;", None))
                        .child(code("return Math.max(0, sum);", new)),
                ),
        )
        .child(
            div()
                .absolute()
                .bottom(px(10.))
                .right(px(22.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(t.edge)
                .bg(t.popup)
                .shadow_lg()
                .child(line("comment", t.dim, "Round the discount first, please"))
                .child(div().flex().child(press("Give it to Claude", true, t))),
        )
        .into_any_element()
}

pub fn search(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let hit = |before, after, place, on: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .when(on, |d| d.bg(t.accent.opacity(0.32)))
            .child(icon("file-code", t.dim))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(t.size.mono)
                    .child(before)
                    .child(div().bg(t.found).child("discount"))
                    .child(after),
            )
            .child(div().flex_none().text_color(t.faint).child(place))
    };
    div()
        .flex()
        .size_full()
        .justify_center()
        .child(
            plate(t)
                .bg(t.popup)
                .border_color(t.edge)
                .rounded(px(10.))
                .p(px(6.))
                .gap(px(2.))
                .child(
                    line("search", t.dim, "discount")
                        .px(px(8.))
                        .pb(px(8.))
                        .pt(px(4.)),
                )
                .child(hit("export function ", "(cart)", "discount.ts 3", true))
                .child(hit("sum -= ", ";", "cart.ts 41", false))
                .child(hit("// the ", " comes first", "invoice.ts 12", false))
                .child(hit(
                    "it(\"",
                    " is never negative\")",
                    "cart.test.ts 20",
                    false,
                )),
        )
        .into_any_element()
}

pub fn editor(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    use hefest_editor::Hl;
    let words = |all: &[(&'static str, Option<Hl>)]| {
        div()
            .flex()
            .whitespace_nowrap()
            .children(all.iter().map(|(w, hl)| {
                div()
                    .text_color(hl.map_or(t.text, |h| t.syntax(h)))
                    .child(*w)
            }))
    };
    let offer = |image, name, about, on: bool| {
        line(image, t.steel, name)
            .px(px(8.))
            .py(px(3.))
            .rounded(px(4.))
            .when(on, |d| d.bg(t.accent.opacity(0.32)))
            .child(div().flex_1())
            .child(div().flex_none().text_color(t.faint).child(about))
    };
    let (key, name, kind, text) = (
        Some(Hl::Keyword),
        Some(Hl::Function),
        Some(Hl::Type),
        Some(Hl::String),
    );
    // Its gaps are part of the words: a row of elements loses spaces at their ends.
    let gap = ("\u{a0}", None);
    plate(t)
        .size_full()
        .relative()
        .p(px(12.))
        .gap(px(4.))
        .font_family(t.size.mono)
        .child(words(&[
            ("export", key),
            gap,
            ("function", key),
            gap,
            ("total", name),
            ("(cart:", None),
            gap,
            ("Cart", kind),
            (")", None),
            gap,
            ("{", None),
        ]))
        .child(words(&[
            gap,
            gap,
            ("log", name),
            ("(", None),
            ("\"total\"", text),
            (");", None),
        ]))
        .child(words(&[
            gap,
            gap,
            ("return", key),
            gap,
            ("cart.li", None),
            ("▏", Some(Hl::Number)),
        ]))
        .child(
            div()
                .absolute()
                .top(px(78.))
                .left(px(92.))
                .w(px(290.))
                .p(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(t.edge)
                .bg(t.popup)
                .shadow_lg()
                .child(offer("note", "lines", "Line[]", true))
                .child(offer("note", "limit", "number", false))
                .child(offer("command", "listAll()", "Line[]", false)),
        )
        .into_any_element()
}

pub fn voice(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let heard = [0.3, 0.6, 1., 0.7, 0.4, 0.8, 0.5, 0.9, 0.35, 0.65, 0.45, 0.2];
    plate(t)
        .size_full()
        .p(px(16.))
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_color(t.ember)
                .child(icon("mic-big", t.ember))
                .child("Listening")
                .child(div().flex().items_center().gap(px(3.)).h(px(28.)).children(
                    heard.map(|h| div().w(px(3.)).h(px(28. * h)).rounded(px(1.)).bg(t.ember)),
                )),
        )
        .child(
            div()
                .text_size(px(t.size.title))
                .line_height(relative(1.5))
                .child("“The login page is slow. I think it loads every order at once.”"),
        )
        .child(
            line(
                "agent",
                t.dim,
                "It lands in the prompt of the agent in front",
            )
            .text_color(t.dim),
        )
        .into_any_element()
}

pub fn night(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let hours = |name, from: f32, to: f32, color: Hsla, what: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(div().flex_none().w(px(96.)).truncate().child(name))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(26.))
                    .rounded(px(5.))
                    .bg(t.text.opacity(0.06))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .h_full()
                            .left(relative(from))
                            .w(relative(to - from))
                            .rounded(px(5.))
                            .bg(color),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .h_full()
                            .left(relative(to))
                            .pl(px(8.))
                            .flex()
                            .items_center()
                            .text_color(t.dim)
                            .child(what),
                    ),
            )
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .justify_center()
        .gap(px(12.))
        .child(hours(
            "Your screen",
            0.,
            0.1,
            t.text.opacity(0.4),
            "off since 22:40",
        ))
        .child(hours("Claude", 0.02, 0.34, t.ember, "done at 0:40"))
        .child(hours("Codex", 0.05, 0.62, t.ember, "done at 3:00"))
        .child(hours(
            "The computer",
            0.,
            0.62,
            t.accent,
            "now it may sleep",
        ))
        .into_any_element()
}

pub fn tasks(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let task = |image, color: Hsla, key: &'static str, name, from| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .h(px(t.size.row))
            .child(icon(image, color))
            .when(!key.is_empty(), |d| {
                d.child(div().flex_none().text_color(t.faint).child(key))
            })
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(div().flex_none().text_color(t.dim).child(from))
    };
    plate(t)
        .size_full()
        .py(px(8.))
        .justify_center()
        .child(task(
            "doing",
            t.ember,
            "SHOP-42",
            "Discounts for regular customers",
            "Jira",
        ))
        .child(task(
            "todo",
            t.dim,
            "SHOP-45",
            "Login gives up too early",
            "Jira",
        ))
        .child(task(
            "todo",
            t.dim,
            "#118",
            "Invoice and cart disagree by a cent",
            "GitHub",
        ))
        .child(task(
            "done",
            t.added,
            "",
            "Search finds words with accents",
            "This project",
        ))
        .into_any_element()
}

pub fn brain(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let note = |title, text, by| {
        plate(t)
            .p(px(12.))
            .gap(px(8.))
            .child(line("note", t.steel, title))
            .child(div().text_color(t.dim).child(text))
            .child(div().flex_1())
            .child(div().truncate().text_color(t.faint).child(by))
    };
    row()
        .child(note(
            "Prices",
            "Kept in cents. Round only when they are shown.",
            "Written by you",
        ))
        .child(note(
            "Login",
            "The server allows 5 tries a minute, so wait between them.",
            "Learned by Claude",
        ))
        .child(note(
            "Tests",
            "The cart's need the fake shop: npm run shop.",
            "Learned by Claude",
        ))
        .into_any_element()
}

pub fn previews(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let page = |image, name| {
        plate(t)
            .p(px(12.))
            .gap(px(9.))
            .child(line(image, t.dim, name).text_color(t.dim))
    };
    row()
        .child(
            page("file-text", "README.md")
                .child(
                    div()
                        .text_size(px(t.size.title))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("The shop"),
                )
                .child(bar(0.9, t.faint))
                .child(bar(0.7, t.faint))
                .child(bar(0.4, t.steel)),
        )
        .child(
            page("file-image", "logo.svg").child(
                div().flex().flex_1().items_center().justify_center().child(
                    div()
                        .flex()
                        .child(div().size(px(48.)).rounded_full().bg(t.accent.opacity(0.8)))
                        .child(
                            div()
                                .size(px(48.))
                                .ml(px(-16.))
                                .rounded_full()
                                .bg(t.steel.opacity(0.8)),
                        ),
                ),
            ),
        )
        .child(
            page("file-text", "invoice.pdf").child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(8.))
                    .p(px(10.))
                    .bg(gpui::white())
                    .children(
                        [0.5, 0.9, 0.8, 0.9, 0.3].map(|b| bar(b, gpui::black()).opacity(0.6)),
                    ),
            ),
        )
        .into_any_element()
}

pub fn folders(_: &Workspace, t: Theme, _: &mut Cx) -> AnyElement {
    let repo = |name, branch, files: [&'static str; 3]| {
        plate(t)
            .p(px(12.))
            .gap(px(6.))
            .child(line("folder", t.steel, name))
            .child(line("branch", t.faint, branch).text_color(t.dim))
            .children(files.map(|f| line("file-code", t.faint, f).pl(px(16.))))
    };
    row()
        .child(repo(
            "shop-web",
            "discounts",
            ["cart.ts", "login.ts", "api.ts"],
        ))
        .child(repo(
            "shop-api",
            "main",
            ["orders.go", "prices.go", "login.go"],
        ))
        .into_any_element()
}

pub fn themes(w: &Workspace, t: Theme, cx: &mut Cx) -> AnyElement {
    let now = match w.config.desktop.theme {
        DesktopTheme::Is(name) => Some(name),
        DesktopTheme::Auto => None,
    };
    let one = |name: ThemeName| {
        let on = now.map_or(t.name == name, |n| n == name);
        div()
            .id(name.written())
            .debug_selector(move || format!("tour-theme-{}", name.written()))
            .flex()
            .items_center()
            .gap(px(8.))
            .w(px(156.))
            .h(px(28.))
            .px(px(6.))
            .rounded(px(ROUND))
            .when(on, |d| d.bg(t.active))
            .when(!on, |d| d.text_color(t.dim).hover(|d| d.bg(t.hover)))
            .child(swatch(name))
            .child(div().min_w_0().truncate().child(name.title()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_theme(DesktopTheme::Is(name), window, cx);
            }))
    };
    div()
        .flex()
        .flex_wrap()
        .size_full()
        .content_center()
        .gap(px(4.))
        .children(ThemeName::ALL.map(one))
        .into_any_element()
}
