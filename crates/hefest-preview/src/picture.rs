//! Pixels on their way to a screen.

/// Red, green, blue and opacity, a byte each, row by row. Colours are not multiplied with the
/// opacity.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}×{})", self.width, self.height)
    }
}

/// The two greys behind what can be seen through: both dark and light drawings stand out.
const CHECKS: [u8; 2] = [0xd4, 0xe6];

impl Picture {
    /// Lays it on a checked ground with squares of `side` pixels. Does nothing to one that
    /// hides all of it.
    pub fn on_checks(&mut self, side: u32) {
        let (width, side) = (self.width.max(1) as usize, side.max(1) as usize);
        for (i, p) in self.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if p[3] == 255 {
                continue;
            }
            let (x, y) = (i % width / side, i / width / side);
            let ground = u32::from(CHECKS[(x + y) % 2]);
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + ground * (255 - a)) / 255) as u8;
            }
            p[3] = 255;
        }
    }

    /// The mean colour of a part, given in pixels. Parts that lie outside count for nothing.
    pub fn mean(&self, x: (u32, u32), y: (u32, u32)) -> Option<[u8; 3]> {
        let (x, y) = (
            x.0..x.1.max(x.0 + 1).min(self.width),
            y.0..y.1.max(y.0 + 1).min(self.height),
        );
        let mut sum = [0u64; 3];
        let mut n = 0;
        for y in y {
            let row = (y * self.width) as usize * 4;
            let part = row + x.start as usize * 4..row + x.end as usize * 4;
            for p in self.rgba.get(part)?.as_chunks::<4>().0 {
                for (s, c) in sum.iter_mut().zip(p) {
                    *s += u64::from(*c);
                }
                n += 1;
            }
        }
        (n > 0).then(|| sum.map(|s| (s / n) as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_seen_through_gets_a_ground() {
        let mut p = Picture {
            width: 2,
            height: 1,
            rgba: vec![10, 20, 30, 255, 0, 0, 0, 0],
        };
        p.on_checks(1);
        assert_eq!(p.rgba, [10, 20, 30, 255, 0xe6, 0xe6, 0xe6, 255]);
        assert_eq!(p.mean((0, 1), (0, 1)), Some([10, 20, 30]));
        assert_eq!(p.mean((0, 2), (0, 1)), Some([120, 125, 130]));
        assert_eq!(p.mean((2, 3), (0, 1)), None);
        assert_eq!(p.mean((0, 1), (5, 9)), None);
    }
}
