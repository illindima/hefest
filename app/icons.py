#!/usr/bin/env python3
"""Draws the app's icons: python3 -I icons.py (then look at them, and commit assets/).

Each is drawn once, in units around its middle, and comes out in three sizes: 14 (`-small`),
18, and 20 (`-big`). What makes them one set, and sharp on a screen without Retina:

- the middle of every icon is the middle of the same pixel, so neighbours are in line;
- `n()` puts straight lines on that grid, one pixel wide, with nothing beside them;
- curves and slants, which a grid cannot help, are a little wider to look as heavy.
"""

import os
import re

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "assets")
SIZES = {"-small": (14, 5), "": (18, 6), "-big": (20, 7)}
CURVE = 1.25


class Pen:
    def __init__(self, box, reach):
        self.c, self.reach, self.out = box / 2 - 0.5, reach, []

    def n(self, u):
        """On the grid."""
        v = u * self.reach / 7
        return self.c + (int(abs(v) + 0.5) * (1 if v >= 0 else -1))

    def f(self, u):
        """Between its lines."""
        return self.c + u * self.reach / 7

    def path(self, text, wide=1.0, fill=False):
        """SVG path text whose numbers are units; `~` before one leaves it off the grid. `A5>`
        begins an arc of that radius the long way round, `A5<` the short way."""

        def number(m):
            if m[1]:
                r = round(float(m[2]) * self.reach / 7, 2)
                return f"A{r:g} {r:g} 0 {int(m[3] == '>')} 1 "
            v = (self.f if m[4] else self.n)(float(m[5]))
            return f"{v:.2f}".rstrip("0").rstrip(".")

        d = re.sub(r"(A)([\d.]+)([<>])|(~?)(-?\d+(?:\.\d+)?)", number, text)
        look = 'fill="#000" stroke="none"' if fill else f'stroke-width="{wide:g}"'
        self.out.append(f'<path {look} d="{d}"/>')

    def line(self, text):
        self.path(text)

    def curve(self, text):
        self.path(text, CURVE)

    def ring(self, x, y, r, wide=1.1):
        r = max(1, round(r * self.reach / 7))
        self.out.append(f'<circle stroke-width="{wide:g}" cx="{self.n(x):g}" cy="{self.n(y):g}" r="{r:g}"/>')

    def dot(self, x, y, r=1.0):
        self.out.append(f'<circle fill="#000" stroke="none" cx="{self.n(x):g}" cy="{self.n(y):g}" r="{r:g}"/>')

    def box(self, x, y, x2, y2, round_=2):
        """Four straight sides and round corners."""
        a, b, c, d = self.n(x), self.n(y), self.n(x2), self.n(y2)
        r = min(round_, 1.5 if self.reach < 6 else round_)
        self.out.append(
            f'<rect stroke-width="1" x="{a:g}" y="{b:g}" width="{c - a:g}" height="{d - b:g}" rx="{r:g}"/>'
        )


def page(p):
    p.line("M-5 -7H1L5 -3V7H-5Z")
    p.line("M1 -7V-3H5")


def caret(p, points, wide=1.4):
    """A line through points given in pixels, so that its slants are of 45 degrees."""
    p.out.append(f'<path stroke-width="{wide:g}" d="M' + "L".join(f"{p.c + x:g} {p.c + y:g}" for x, y in points) + '"/>')


def arrow(p, way, x=0, y=0, k=None):
    """`>` that way, its tip `x, y` from where it would be in the middle."""
    k = k or (4 if p.reach == 7 else 3)
    h = k // 2
    tip = [(-k, -h), (0, k - h), (k, -h)]
    turn = {"down": lambda a, b: (a, b), "up": lambda a, b: (a, -b), "right": lambda a, b: (b, a), "left": lambda a, b: (-b, a)}
    caret(p, [(turn[way](a, b)[0] + x, turn[way](a, b)[1] + y) for a, b in tip])


def small(p, a, b):
    return a if p.reach == 5 else b


ICONS = {
    # ---- what Hefest has
    "agent": lambda p: p.curve("M0 -7Q~1.1 ~-1.1 7 0Q~1.1 ~1.1 0 7Q~-1.1 ~1.1 -7 0Q~-1.1 ~-1.1 0 -7Z"),
    "copilot": lambda p: (
        p.box(-5, -6, 0, -1, 2),
        p.box(0, -6, 5, -1, 2),
        p.box(-7, -1, 7, 6, 2.5),
        p.line("M-3 2V3M3 2V3"),
    ),
    "codex": lambda p: (p.path("M-4 -6H4L7 0L4 6H-4L-7 0Z", 1.25), p.ring(0, 0, 2)),
    "kiro": lambda p: (
        p.curve("M-5 7V-1Q-5 -7 0 -7Q5 -7 5 -1V7L~2.5 5L0 7L~-2.5 5Z"),
        p.line(small(p, "M-2 -2V-1M2 -2V-1", "M-2 -2V0M2 -2V0")),
    ),
    "brain": lambda p: (
        p.curve("M0 -6Q-3 -8 -4 -4Q-7 -4 -6 -1Q-8 1 -6 3Q-6 6 -3 6Q-1 8 0 6"),
        p.curve("M0 -6Q3 -8 4 -4Q7 -4 6 -1Q8 1 6 3Q6 6 3 6Q1 8 0 6"),
        p.line("M0 -6V6"),
        p.line(small(p, "M-5 0H-3M5 1H3", "M-6 -1H-3V-3M6 1H3V3")),
    ),
    "tasks": lambda p: (
        caret(p, small(p, [(-5, -3), (-4, -2), (-2, -4)], [(-6, -4), (-5, -3), (-2, -6)]), 1.25),
        caret(p, small(p, [(-5, 3), (-4, 4), (-2, 2)], [(-6, 4), (-5, 5), (-2, 2)]), 1.25),
        p.line("M1 -4H7M1 4H7"),
    ),
    "trees": lambda p: (
        p.box(-7, -6, -1, 6, 1.5),
        p.box(2, -6, 7, -1, 1.5),
        p.box(2, 2, 7, 6, 1.5),
    ),
    # ---- files
    "folder": lambda p: p.line("M-7 -5H-2L0 -3H7V6H-7Z"),
    "file": page,
    "file-code": lambda p: (page(p), p.path("M~-1.2 0L~-3 2L~-1.2 4M~1.2 0L~3 2L~1.2 4", 1.1)),
    "file-text": lambda p: (page(p), p.line("M-2 0H2M-2 3H2")),
    "file-image": lambda p: (
        p.box(-7, -6, 7, 6, 1.5),
        p.path("M-7 4L-3 0L0 3L3 0L7 4", 1.1),
        p.dot(3, -3, 1),
    ),
    "files": lambda p: (p.line("M-3 -7H3L6 -4V4H-3Z"), p.line("M-6 -3V7H3")),
    "note": lambda p: (p.line("M-6 -6H6V2L2 6H-6Z"), p.line("M6 2H2V6"), p.line("M-3 -3H3M-3 0H0")),
    # ---- git
    "branch": lambda p: (
        p.ring(-4, -5, 2),
        p.ring(-4, 5, 2),
        p.ring(4, -4, 2),
        p.line("M-4 -3V3"),
        p.curve("M4 -2Q4 1 0 1H-4"),
    ),
    "commit": lambda p: (p.ring(0, 0, 3), p.line("M-7 0H-3M3 0H7")),
    "pull": lambda p: (p.line("M0 -7V2M-5 6H5"), arrow(p, "down", y=small(p, -1, 0))),
    "history": lambda p: (p.ring(0, 0, 7), p.line("M0 -4V0H3")),
    # ---- signs
    "check": lambda p: caret(p, small(p, [(-4, 0), (-1, 3), (4, -2)], [(-5, 0), (-2, 3), (5, -4)]), 1.5),
    "close": lambda p: (
        caret(p, [(-k, -k), (k, k)], 1.3)
        or caret(p, [(k, -k), (-k, k)], 1.3)
        for k in [small(p, 3, 4)]
    ),
    "plus": lambda p: p.line("M0 -6V6M-6 0H6"),
    "minus": lambda p: p.line("M-6 0H6"),
    "more": lambda p: (p.dot(-5, 0, 1.1), p.dot(0, 0, 1.1), p.dot(5, 0, 1.1)),
    "down": lambda p: arrow(p, "down"),
    "right": lambda p: arrow(p, "right"),
    "left": lambda p: arrow(p, "left"),
    "up": lambda p: (p.line("M0 -6V6"), arrow(p, "up", y=small(p, -2, -3 if p.reach == 6 else -4))),
    "fold": lambda p: (arrow(p, "down", y=-4, k=3), arrow(p, "up", y=4, k=3)),
    "unfold": lambda p: (arrow(p, "up", y=-3, k=3), arrow(p, "down", y=3, k=3)),
    "warning": lambda p: (p.curve("M0 -6L7 6H-7Z"), p.line("M0 -2V2"), p.dot(0, 4, 0.8)),
    "error": lambda p: (p.ring(0, 0, 7), p.path("M~-2.4 ~-2.4L~2.4 ~2.4M~2.4 ~-2.4L~-2.4 ~2.4", CURVE)),
    # ---- how far a task is
    "todo": lambda p: p.ring(0, 0, 6),
    "doing": lambda p: (p.ring(0, 0, 6), p.path("M~0 ~-3.6A3.6<~0 ~3.6Z", fill=True)),
    "done": lambda p: (p.ring(0, 0, 6), p.path("M~-2.8 ~0.2L~-0.8 ~2.2L~3 ~-1.8", 1.3)),
    # ---- doing things
    "search": lambda p: (p.ring(-1, -1, 5), p.path("M~2.8 ~2.8L7 7", 1.5)),
    "command": lambda p: (caret(p, small(p, [(-4, -4), (0, 0), (-4, 4)], [(-6, -5), (-1, 0), (-6, 5)])), p.line("M1 5H7")),
    "terminal": lambda p: (
        p.box(-7, -6, 7, 6, 2),
        caret(p, small(p, [(-3, -2), (-1, 0), (-3, 2)], [(-4, -3), (-1, 0), (-4, 3)]), 1.25),
        p.line("M1 3H4"),
    ),
    "comment": lambda p: p.line("M-7 -6H7V4H-1L-4 7V4H-7Z"),
    "copy": lambda p: (p.box(-3, -3, 6, 6, 1.5), p.line("M3 -6H-6V3")),
    "edit": lambda p: p.path("M3 -6L6 -3L-3 6H-6V3Z", 1.1),
    "eye": lambda p: (p.curve("M-7 0Q-4 -5 0 -5Q4 -5 7 0Q4 5 0 5Q-4 5 -7 0Z"), p.ring(0, 0, 2)),
    "globe": lambda p: (p.ring(0, 0, 7), p.line("M-7 0H7"), p.curve("M0 -7Q-6 0 0 7Q6 0 0 -7")),
    "plug": lambda p: (
        p.line("M-3 -7V-3M3 -7V-3M-5 -3H5V0M-5 -3V0M0 4V7"),
        p.curve("M-5 0Q-5 4 0 4Q5 4 5 0"),
    ),
    "keyboard": lambda p: (
        p.box(-7, -5, 7, 5, 2),
        p.line("M-3 2H3"),
        *(p.dot(x, -1, 0.75) for x in (-4, 0, 4)),
    ),
    "user": lambda p: (p.ring(0, -4, small(p, 2.8, 3)), p.curve("M-6 7Q-6 2 0 2Q6 2 6 7")),
    "pin": lambda p: (p.line("M-4 -7H4M-5 2H5M0 2V7"), p.line("M-3 -7V-1L-5 2M3 -7V-1L5 2")),
    "play": lambda p: p.path("M-4 -6L6 0L-4 6Z", 1.15),
    "refresh": lambda p: (p.curve("M~6 ~0A6>~4.2 ~-4.2L6 -3"), p.line("M6 -7V-3H2")),
    "undo": lambda p: (p.line("M-6 -2H2"), p.curve("M2 -2Q6 -2 6 2Q6 6 2 6H-2"), p.curve("M-3 -5L-6 -2L-3 1")),
    "trash": lambda p: (
        p.line("M-6 -4H6M-2 -4V-6H2V-4"),
        p.line("M-5 -4V6H5V-4"),
        p.line("M-2 -1V3M2 -1V3"),
    ),
    "cup": lambda p: (
        p.line("M-7 -2H4V3"),
        p.curve("M4 -2V3Q4 6 1 6H-4Q-7 6 -7 3V-2"),
        p.curve("M4 -1Q7 -1 7 1Q7 3 4 3"),
        p.line("M-4 -7V-5M1 -7V-5"),
    ),
    "zoom": lambda p: (p.path("M-6 6L6 -6", 1.15), p.line("M1 -6H6V-1M-1 6H-6V1")),
    "sidebar": lambda p: (p.box(-7, -6, 7, 6, 2), p.line("M-3 -6V6")),
    "split": lambda p: (p.box(-7, -6, 7, 6, 2), p.line("M0 -6V6")),
    "sliders": lambda p: (
        p.line("M-7 -4H0M4 -4H7M-7 4H-4M0 4H7"),
        p.ring(2, -4, 2),
        p.ring(-2, 4, 2),
    ),
}


for name, draw in ICONS.items():
    for end, (box, reach) in SIZES.items():
        pen = Pen(box, reach)
        # Some are drawn in a loop.
        list(draw(pen) or ())
        with open(os.path.join(HERE, name + end + ".svg"), "w", encoding="utf-8") as f:
            f.write(
                f'<svg xmlns="http://www.w3.org/2000/svg" width="{box}" height="{box}" viewBox="0 0 {box} {box}" '
                'fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round">'
                + "".join(pen.out)
                + "</svg>\n"
            )
print(len(ICONS), "icons in", len(SIZES), "sizes")
