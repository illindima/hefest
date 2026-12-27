//! The mouse wheel and the trackpad, where they zoom.

use gpui::ScrollDelta;

use crate::base::platform::MAC;

/// How far fingers move on a trackpad for one step of the zoom, in pixels.
const PULL: f32 = 40.;

/// Turns of the wheel with `⌘` held, as steps of the zoom.
#[derive(Debug, Default)]
pub struct Turns(f32);

impl Turns {
    /// `Some(true)`: larger. At most one step for one event, however fast it goes.
    pub fn turn(&mut self, delta: ScrollDelta) -> Option<bool> {
        let part = match delta {
            // A slow notch can be a tenth of a line on macOS, where each comes alone. On
            // Windows it is a line or more, and fine wheels send parts of it.
            ScrollDelta::Lines(d) if MAC && d.y != 0. => d.y.signum(),
            ScrollDelta::Lines(d) => d.y.clamp(-1., 1.),
            ScrollDelta::Pixels(d) => (f32::from(d.y) / PULL).clamp(-1., 1.),
        };
        if part * self.0 < 0. {
            self.0 = 0.;
        }
        self.0 += part;
        // A little less than one: three thirds may not make a whole.
        let up = (self.0.abs() > 0.99).then_some(self.0 > 0.)?;
        self.0 = 0.;
        Some(up)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn the_wheel_zooms_a_step_at_a_time() {
        let mut turns = Turns::default();
        let lines = |y| ScrollDelta::Lines(point(0., y));
        assert_eq!(turns.turn(lines(3.)), Some(true));
        assert_eq!(turns.turn(lines(-3.)), Some(false));
        // A trackpad has to go some way, and turning back starts again.
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        let mut went = |all: &[f32]| -> Vec<Option<bool>> {
            all.iter().map(|y| turns.turn(pixels(*y))).collect()
        };
        assert_eq!(went(&[15., 15., 15.]), [None, None, Some(true)]);
        assert_eq!(went(&[30., -15., -30.]), [None, None, Some(false)]);
        assert_eq!(went(&[900., 0.]), [Some(true), None]);
    }
}
