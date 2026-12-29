//! The logo, in characters.

use std::time::Duration;

use gpui::{Animation, AnimationExt};

use super::*;

/// The terminal app's logo.
pub const LOGO: [&str; 6] = [
    "██╗  ██╗███████╗███████╗███████╗███████╗████████╗",
    "██║  ██║██╔════╝██╔════╝██╔════╝██╔════╝╚══██╔══╝",
    "███████║█████╗  █████╗  █████╗  ███████╗   ██║   ",
    "██╔══██║██╔══╝  ██╔══╝  ██╔══╝  ╚════██║   ██║   ",
    "██║  ██║███████╗██║     ███████╗███████║   ██║   ",
    "╚═╝  ╚═╝╚══════╝╚═╝     ╚══════╝╚══════╝   ╚═╝   ",
];

pub const COLUMNS: f32 = 49.;

/// Metal out of the forge: white-hot at the top, cooling downwards.
pub const HEAT: [u32; 6] = [0xfff1dc, 0xffd6a0, 0xffb066, 0xff8b3d, 0xee6a2c, 0xcf4a26];

/// On white, the hottest is orange.
pub const HEAT_ON_WHITE: [u32; 6] = [0xf59332, 0xec7c22, 0xe06616, 0xcb5210, 0xb0400f, 0x8f300f];

/// The straight pieces a frame character is made of, in a cell of `w` by `h`: x, y, width,
/// height. Its lines are double, as in a terminal.
pub fn strokes(c: char, w: f32, h: f32) -> Vec<[f32; 4]> {
    let (cx, cy) = ((w / 2.).floor(), (h / 2.).floor());
    let (near, far) = (-2., 1.);
    // Which way the arms go: right or left, down or up.
    let (right, down) = match c {
        '═' => return vec![[0., cy + near, w, 1.], [0., cy + far, w, 1.]],
        '║' => return vec![[cx + near, 0., 1., h], [cx + far, 0., 1., h]],
        '╔' => (true, true),
        '╗' => (false, true),
        '╚' => (true, false),
        '╝' => (false, false),
        _ => return vec![],
    };
    let mut out = Vec::new();
    for outer in [true, false] {
        let x = cx + if right == outer { near } else { far };
        let y = cy + if down == outer { near } else { far };
        out.push(if right {
            [x, y, w - x, 1.]
        } else {
            [0., y, x + 1., 1.]
        });
        out.push(if down {
            [x, y, 1., h - y]
        } else {
            [x, 0., 1., y + 1.]
        });
    }
    out
}

/// How much one of the logo's rows glows, once `lit` of the fire is: the lower ones follow.
fn glow(row: usize, lit: f32) -> f32 {
    0.12 + 0.88 * (lit * 8. - row as f32).clamp(0., 1.) * lit.min(1.)
}

/// The logo, which takes fire from the top once it is seen. After that nothing moves.
pub fn lit_logo(w: f32, t: Theme) -> impl IntoElement {
    let fire = Animation::new(Duration::from_millis(800)).with_easing(gpui::ease_in_out);
    let place = div().flex_none().h(px(12. * w));
    place.with_animation("logo", fire, move |d, lit| d.child(logo(w, lit, t)))
}

/// The logo in cells of `w` by `2w`, on whole pixels.
fn logo(w: f32, lit: f32, t: Theme) -> impl IntoElement {
    let h = w * 2.;
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let (left, top) = (bounds.origin.x.floor(), bounds.origin.y.floor());
            let heat = if t.dark { HEAT } else { HEAT_ON_WHITE };
            for (row, (line, color)) in LOGO.iter().zip(heat).enumerate() {
                let color = Hsla::from(rgb(color)).opacity(glow(row, lit));
                for (column, c) in line.chars().enumerate() {
                    let at = point(left + px(column as f32 * w), top + px(row as f32 * h));
                    let mut paint = |[x, y, w, h]: [f32; 4], color| {
                        let from = at + point(px(x), px(y));
                        let piece = Bounds::new(from, size(px(w), px(h)));
                        window.paint_quad(fill(piece, color));
                    };
                    if c == '█' {
                        paint([0., 0., w, h], color);
                    }
                    for s in strokes(c, w, h) {
                        paint(s, color.opacity(0.5));
                    }
                }
            }
        },
    )
    .flex_none()
    .w(px(COLUMNS * w))
    .h(px(6. * h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fire_goes_down_and_all_of_it_glows_in_the_end() {
        for row in 0..LOGO.len() {
            assert!(glow(row, 1.) > 0.999, "{row}");
            assert!(glow(row, 0.) < 0.2, "{row}");
        }
        assert!(glow(0, 0.4) > glow(5, 0.4));
    }

    #[test]
    fn the_logo_is_drawn_whole() {
        assert!(LOGO.iter().all(|l| l.chars().count() == COLUMNS as usize));
        // Lines meet at the edges of their cells, and stay inside.
        for c in "═║╔╗╚╝".chars() {
            let all = strokes(c, 8., 16.);
            assert!(!all.is_empty(), "{c}");
            for [x, y, w, h] in all {
                assert!(x >= 0. && y >= 0. && x + w <= 8. && y + h <= 16., "{c}");
                assert!(w == 1. || h == 1., "{c}");
            }
        }
        assert!(strokes('█', 8., 16.).is_empty());
    }
}
