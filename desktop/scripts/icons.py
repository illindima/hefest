#!/usr/bin/env python3
"""Draws the app's icons: python3 -I scripts/icons.py (then look at them, and commit assets/icons/).

Each is drawn once, in units around its middle, and comes out in three sizes: 14 (`-small`),
18, and 20 (`-big`). What makes them one set, bold, and sharp on a screen without Retina:

- lines are two pixels wide, and `n()` puts the straight ones where they cover those two exactly;
- curves and slants, which a grid cannot help, are a little wider to look as heavy;
- there is little inside an outline: a detail with less than two pixels around it is only a blot;
- what is solid has a second, soft tone inside its outline: a folder is a thing, a plus is not.
"""

import os
import re

HERE = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "assets", "icons")
# Box, how far a drawing reaches from the middle, and how wide its lines are.
SIZES = {"-small": (14, 6, 2), "": (18, 7, 2), "-big": (20, 7, 2)}
CURVE = 1.25
# How much of the color is inside an outline.
SOFT = 0.18


class Pen:
    def __init__(self, box, reach, wide):
        self.c, self.reach, self.wide, self.out = box / 2, reach, wide, []

    def w(self, k):
        """How wide a line is drawn that is `k` times as wide as a straight one."""
        return round(self.wide * (1 + (k - 1) * 0.25), 2)

    def n(self, u):
        """On the grid."""
        v = u * self.reach / 7
        return self.c + int(abs(v) + 0.5) * (1 if v >= 0 else -1)

    def f(self, u):
        """Between its lines."""
        return self.c + u * self.reach / 7

    def path(self, text, wide=1.0, fill=False, soft=False, faint=False):
        """SVG path text whose numbers are units; `~` before one leaves it off the grid. `A5>`
        begins an arc of that radius the long way round, `A5<` the short way."""

        def number(m):
            if m[1]:
                r = round(float(m[2]) * self.reach / 7, 2)
                return f"A{r:g} {r:g} 0 {int(m[3] == '>')} 1 "
            v = (self.f if m[4] else self.n)(float(m[5]))
            return f"{v:.2f}".rstrip("0").rstrip(".")

        d = re.sub(r"(A)([\d.]+)([<>])|(~?)(-?\d+(?:\.\d+)?)", number, text)
        if soft:
            self.out.append(f'<path fill="#000" fill-opacity="{SOFT}" stroke="none" d="{d}"/>')
        faint = f' fill-opacity="{SOFT}"' if faint else ""
        look = f'fill="#000"{faint} stroke="none"' if fill else f'stroke-width="{self.w(wide):g}"'
        self.out.append(f'<path {look} d="{d}"/>')

    def line(self, text, soft=False):
        self.path(text, soft=soft)

    def curve(self, text, soft=False):
        self.path(text, CURVE, soft=soft)

    def shape(self, corners, round_=1.5, soft=True):
        """A closed outline of straight lines, with round corners. `corners` are units, and a
        third number is that corner's own radius."""
        pts = [(self.n(c[0]), self.n(c[1]), c[2] if len(c) > 2 else round_) for c in corners]
        d = ""
        for i, (x, y, r) in enumerate(pts):
            ends = []
            for a, b, _ in (pts[i - 1], pts[(i + 1) % len(pts)]):
                far = ((a - x) ** 2 + (b - y) ** 2) ** 0.5
                k = min(r, far / 2) / far
                ends.append((x + (a - x) * k, y + (b - y) * k))
            (a, b), (e, f) = ends
            d += f"{'L' if d else 'M'}{a:.2f} {b:.2f}Q{x:g} {y:g} {e:.2f} {f:.2f}"
        if soft:
            self.out.append(f'<path fill="#000" fill-opacity="{SOFT}" stroke="none" d="{d}Z"/>')
        self.out.append(f'<path stroke-width="{self.wide:g}" d="{d}Z"/>')

    def ring(self, x, y, r, wide=1.1, soft=False):
        r = max(1, round(r * self.reach / 7))
        if soft:
            self.out.append(f'<circle fill="#000" fill-opacity="{SOFT}" stroke="none" cx="{self.n(x):g}" cy="{self.n(y):g}" r="{r:g}"/>')
        self.out.append(f'<circle stroke-width="{self.w(wide):g}" cx="{self.n(x):g}" cy="{self.n(y):g}" r="{r:g}"/>')

    def dot(self, x, y):
        """Four whole pixels."""
        x, y = self.n(x) - 1, self.n(y) - 1
        self.out.append(f'<rect fill="#000" stroke="none" x="{x:g}" y="{y:g}" width="2" height="2" rx="0.5"/>')

    def box(self, x, y, x2, y2, round_=2, soft=False):
        """Four straight sides and round corners."""
        a, b, c, d = self.n(x), self.n(y), self.n(x2), self.n(y2)
        r = min(round_, 1.5 if self.reach < 6 else round_)
        if soft:
            self.out.append(
                f'<rect fill="#000" fill-opacity="{SOFT}" stroke="none" x="{a:g}" y="{b:g}" width="{c - a:g}" height="{d - b:g}" rx="{r:g}"/>'
            )
        self.out.append(
            f'<rect stroke-width="{self.wide:g}" x="{a:g}" y="{b:g}" width="{c - a:g}" height="{d - b:g}" rx="{r:g}"/>'
        )


def page(p, soft=True):
    p.shape([(-6, -7), (1, -7, 0.5), (6, -2, 0.5), (6, 7), (-6, 7)], soft=soft)
    p.line("M1 -7V-2H6")


def caret(p, points, wide=1.4):
    """A line through points given in pixels, so that its slants are of 45 degrees."""
    p.out.append(f'<path stroke-width="{p.w(wide):g}" d="M' + "L".join(f"{p.c + x:g} {p.c + y:g}" for x, y in points) + '"/>')


def arrow(p, way, x=0, y=0, k=None):
    """`>` that way, its tip `x, y` from where it would be in the middle."""
    k = k or (4 if p.reach == 7 else 3)
    h = k // 2
    tip = [(-k, -h), (0, k - h), (k, -h)]
    turn = {"down": lambda a, b: (a, b), "up": lambda a, b: (a, -b), "right": lambda a, b: (b, a), "left": lambda a, b: (-b, a)}
    caret(p, [(turn[way](a, b)[0] + x, turn[way](a, b)[1] + y) for a, b in tip])


def small(p, a, b):
    return a if p.reach < 7 else b


ICONS = {
    # ---- what Hefest has
    "agent": lambda p: p.curve("M0 -7Q~1.1 ~-1.1 7 0Q~1.1 ~1.1 0 7Q~-1.1 ~1.1 -7 0Q~-1.1 ~-1.1 0 -7Z", True),
    "copilot": lambda p: (
        p.box(-5, -7, 0, -2, 2),
        p.box(0, -7, 5, -2, 2),
        p.box(-7, -2, 7, 6, 2.5, True),
        p.line("M-3 2V2.6M3 2V2.6"),
    ),
    "codex": lambda p: (p.path("M-4 -6H4L7 0L4 6H-4L-7 0Z", 1.25, soft=True), p.dot(0, 0)),
    "kiro": lambda p: (
        p.curve("M-5 7V-1Q-5 -7 0 -7Q5 -7 5 -1V7L~2.5 5L0 7L~-2.5 5Z", True),
        p.line(small(p, "M-2 -2V-1M2 -2V-1", "M-2 -2V0M2 -2V0")),
    ),
    "brain": lambda p: (
        p.curve("M0 -6Q-3 -8 -4 -4Q-7 -4 -6 -1Q-8 1 -6 3Q-6 6 -3 6Q-1 8 0 6"),
        p.curve("M0 -6Q3 -8 4 -4Q7 -4 6 -1Q8 1 6 3Q6 6 3 6Q1 8 0 6", True),
        p.line("M0 -6V6"),
    ),
    "tasks": lambda p: (
        caret(p, small(p, [(-5, -3), (-4, -2), (-2, -4)], [(-6, -4), (-5, -3), (-2, -6)]), 1.25),
        caret(p, small(p, [(-5, 3), (-4, 4), (-2, 2)], [(-6, 4), (-5, 5), (-2, 2)]), 1.25),
        p.line("M1 -4H7M1 4H7"),
    ),
    # One place, and what hangs off it.
    "trees": lambda p: (
        p.box(-7, -7, -2, -3, 1.5, True),
        p.line("M-5 -3V5H1M-5 -1H1" if p.reach == 7 else "M-5 -3V5H1M-5 0H1"),
        p.box(2, -3, 7, 1, 1.5, True) if p.reach == 7 else p.line("M4 0H7"),
        p.box(2, 4, 7, 7, 1.5, True) if p.reach == 7 else p.line("M4 5H7"),
    ),
    # Lines added and taken out.
    "changes": lambda p: (p.box(-6, -7, 6, 7, 2, True), p.line("M0 -5V1M-3 -2H3M-3 4H3")),
    # The sign on the key.
    # ---- files
    "folder": lambda p: p.shape([(-7, -5), (-2, -5, 1), (0, -3, 1), (7, -3), (7, 6), (-7, 6)]),
    "file": lambda p: page(p, False),
    "file-code": lambda p: (page(p, False), p.line("M-2 1H2M-2 4H0")),
    "file-text": lambda p: (page(p, False), p.line("M-2 1H2M-2 4H2")),
    "file-image": lambda p: (
        p.box(-7, -6, 7, 6, 1.5),
        p.path("M-7 4L-3 0L3 6", 1.1),
        p.dot(3, -2),
    ),
    "files": lambda p: (p.shape([(-3, -7), (3, -7, 0.5), (6, -4, 0.5), (6, 4), (-3, 4)]), p.line("M-6 -3V7H3")),
    "note": lambda p: (p.shape([(-6, -6), (6, -6), (6, 2, 0.5), (2, 6, 0.5), (-6, 6)]), p.line("M6 2H2V6"), p.line("M-2 -2H2")),
    # ---- git
    "branch": lambda p: (
        p.ring(-4, -5, 2, soft=True),
        p.ring(-4, 5, 2, soft=True),
        p.ring(4, -4, 2, soft=True),
        p.line("M-4 -3V3"),
        p.curve("M4 -2Q4 1 0 1H-4"),
    ),
    "commit": lambda p: (p.ring(0, 0, 3, soft=True), p.line("M-7 0H-3M3 0H7")),
    "pull": lambda p: (p.line("M0 -7V2M-5 6H5"), arrow(p, "down", y=small(p, -1, 0))),
    "push": lambda p: (p.line("M0 -6V2M-5 6H5"), arrow(p, "up", y=small(p, -3, -3 if p.reach == 6 else -4))),
    "history": lambda p: (p.ring(0, 0, 7, soft=True), p.line("M0 -4V0H3")),
    # ---- signs
    "check": lambda p: caret(p, small(p, [(-4, 0), (-1, 3), (4, -2)], [(-5, 0), (-2, 3), (5, -4)]), 1.5),
    "close": lambda p: (
        caret(p, [(-k, -k), (k, k)], 1.3)
        or caret(p, [(k, -k), (-k, k)], 1.3)
        for k in [small(p, 3, 4)]
    ),
    "plus": lambda p: p.line("M0 -6V6M-6 0H6"),
    "minus": lambda p: p.line("M-6 0H6"),
    "cut": lambda p: (p.ring(-4, 5, 2), p.ring(4, 5, 2), p.path("M-3 3L4 -7M3 3L-4 -7")),
    "more": lambda p: (p.dot(-5, 0), p.dot(0, 0), p.dot(5, 0)),
    "down": lambda p: arrow(p, "down"),
    "right": lambda p: arrow(p, "right"),
    "left": lambda p: arrow(p, "left"),
    "up": lambda p: (p.line("M0 -6V6"), arrow(p, "up", y=small(p, -2, -3 if p.reach == 6 else -4))),
    "above": lambda p: arrow(p, "up"),
    "fold": lambda p: (arrow(p, "down", y=-4, k=3), arrow(p, "up", y=4, k=3)),
    "unfold": lambda p: (arrow(p, "up", y=-3, k=3), arrow(p, "down", y=3, k=3)),
    "warning": lambda p: (p.curve("M0 -6L7 6H-7Z", True), p.line("M0 -1V1"), p.dot(0, 4)),
    "error": lambda p: (p.ring(0, 0, 7, soft=True), p.path("M~-2.4 ~-2.4L~2.4 ~2.4M~2.4 ~-2.4L~-2.4 ~2.4", CURVE)),
    # ---- how far a task is
    "working": lambda p: (
        p.out.append(f'<circle stroke-width="2" stroke-opacity="0.3" cx="{p.c:g}" cy="{p.c:g}" r="{p.reach - 1:g}"/>'),
        p.path("M~0 ~-6A6<~5.2 ~3" if p.reach == 7 else "M~0 ~-5.83A5.83<~5.05 ~2.9", 1.0),
    ),
    "asking": lambda p: (
        p.out.append(f'<circle fill="#000" stroke="none" cx="{p.c:g}" cy="{p.c:g}" r="{p.reach:g}" mask="url(#sign)"/>'),
        p.out.insert(0, f'<mask id="sign"><rect width="{2 * p.c:g}" height="{2 * p.c:g}" fill="#fff" stroke="none"/><path stroke="#000" stroke-width="2" d="M{p.c:g} {p.c - (3 if p.reach < 7 else 4):g}V{p.c + (0 if p.reach < 7 else 1):g}M{p.c:g} {p.c + (3 if p.reach < 7 else 3):g}v.1"/></mask>'),
    ),
    "todo": lambda p: p.ring(0, 0, 6),
    "doing": lambda p: (p.ring(0, 0, 6), p.path("M~0 ~-3.6A3.6<~0 ~3.6Z", fill=True)),
    "done": lambda p: (p.ring(0, 0, 6, soft=True), p.path("M~-2.8 ~0.2L~-0.8 ~2.2L~3 ~-1.8", 1.3)),
    # ---- doing things
    "search": lambda p: (p.ring(-1, -1, 5, soft=True), p.path("M~2.8 ~2.8L7 7", 1.5)),
    "command": lambda p: (caret(p, small(p, [(-4, -4), (0, 0), (-4, 4)], [(-6, -5), (-1, 0), (-6, 5)])), p.line("M1 5H7")),
    "terminal": lambda p: (
        p.box(-7, -6, 7, 6, 2),
        caret(p, small(p, [(-3, -2), (-1, 0), (-3, 2)], [(-4, -3), (-1, 0), (-4, 3)])),
        p.line(small(p, "M2 3H3", "M1 3H4")),
    ),
    "comment": lambda p: p.shape([(-7, -6), (7, -6), (7, 4), (-1, 4, 0.5), (-4, 7, 0.5), (-4, 4, 0.5), (-7, 4)]),
    "window": lambda p: (p.path("M-7 -6H7V-2H-7Z", fill=True, faint=True), p.box(-7, -6, 7, 6, 2), p.line("M-7 -2H7")),
    "copy": lambda p: (p.box(-3, -3, 6, 6, 1.5, True), p.line("M3 -6H-6V3")),
    "edit": lambda p: p.path("M3 -6L6 -3L-3 6H-6V3Z", 1.1, soft=True),
    "eye": lambda p: (p.curve("M-7 0Q-4 -6 0 -6Q4 -6 7 0Q4 6 0 6Q-4 6 -7 0Z"), p.dot(0, 0)),
    "globe": lambda p: (p.ring(0, 0, 7), p.line("M-7 0H7"), p.path("M0 -7Q-7 0 0 7Q7 0 0 -7", 0.6)),
    "plug": lambda p: (
        p.line("M-3 -7V-3M3 -7V-3M0 4V7"),
        p.path("M-5 -3H5V0Q5 4 0 4Q-5 4 -5 0Z", 1.1, soft=True),
    ),
    "keyboard": lambda p: (
        p.box(-7, -5, 7, 5, 2),
        p.line("M-2 2H2"),
        *(p.dot(x, -1) for x in (-4, 0, 4)),
    ),
    "user": lambda p: (p.ring(0, -4, small(p, 2.8, 3), soft=True), p.curve("M-6 7Q-6 2 0 2Q6 2 6 7", True)),
    "pin": lambda p: (p.line("M-4 -7H4M-5 2H5M0 2V7"), p.line("M-3 -7V-1L-5 2M3 -7V-1L5 2")),
    "play": lambda p: p.path("M-4 -6L6 0L-4 6Z", 1.15, soft=True),
    "refresh": lambda p: (p.curve("M~6 ~0A6>~4.2 ~-4.2L6 -3"), p.line("M6 -7V-3H2")),
    "undo": lambda p: (p.line("M-6 -2H2"), p.curve("M2 -2Q6 -2 6 2Q6 6 2 6H-2"), p.curve("M-3 -5L-6 -2L-3 1")),
    "trash": lambda p: (
        p.line("M-6 -4H6M-2 -4V-6H2V-4"),
        p.line("M-5 -4V6H5V-4", True),
        p.line("M0 0V2"),
    ),
    "cup": lambda p: (
        p.line("M-7 -2H4V3"),
        p.curve("M4 -2V3Q4 6 1 6H-4Q-7 6 -7 3V-2", True),
        p.curve("M4 -1Q7 -1 7 1Q7 3 4 3"),
        p.line("M-4 -7V-5M1 -7V-5"),
    ),
    "zoom": lambda p: (p.path("M-6 6L6 -6", 1.15), p.line("M1 -6H6V-1M-1 6H-6V1")),
    "sidebar": lambda p: (p.path("M-7 -6H-3V6H-7Z", fill=True, faint=True), p.box(-7, -6, 7, 6, 2), p.line("M-3 -6V6")),
    "split": lambda p: (p.path("M0 -6H7V6H0Z", fill=True, faint=True), p.box(-7, -6, 7, 6, 2), p.line("M0 -6V6")),
    "split-down": lambda p: (p.path("M-7 0H7V6H-7Z", fill=True, faint=True), p.box(-7, -6, 7, 6, 2), p.line("M-7 0H7")),
    # The window as each mode draws it.
    "simple": lambda p: (p.box(-7, -6, 7, 6, 2, True), p.line("M-7 -2H7")),
    "shelf": lambda p: (p.path("M-7 2H7V6H-7Z", fill=True, faint=True), p.box(-7, -6, 7, 6, 2), p.line("M-7 1H7M0 1V6")),
    "panes": lambda p: (p.path("M0 -6H7V6H0Z", fill=True, faint=True), p.box(-7, -6, 7, 6, 2), p.line("M0 -6V6M0 0H7")),
    "layout": lambda p: (p.box(-7, -7, -1, -1, 1.5, True), p.box(2, -7, 7, -1, 1.5), p.box(-7, 2, -1, 7, 1.5), p.box(2, 2, 7, 7, 1.5, True)),
    "grip": lambda p: [p.dot(x, y) for y in (-4, 0, 4) for x in (-2, 2)],
    "mic": lambda p: (p.box(-3, -7, 3, 2, 3, True), p.curve("M-6 -1Q-6 5 0 5Q6 5 6 -1"), p.line("M0 5V7")),
    # Sound, as it is drawn wherever one talks with a machine.
    "voice": lambda p: [p.line(f"M{x} -{h}V{h}") for x, h in zip(small(p, (-7, -3.5, 0, 3.5, 7), (-6, -3, 0, 3, 6)), (1, 4, 7, 4, 1))],
    "stop": lambda p: p.path("M-4 -4H4V4H-4Z", soft=True),
    "bug": lambda p: (p.box(-3, -4, 3, 6, 3, True), p.line("M-7 1H-3M3 1H7M0 -1V6"), p.path("M-6 -4L-3 -2M6 -4L3 -2M-6 6L-3 4M6 6L3 4M-2 -7L-1 -5M2 -7L1 -5", 1.1)),
    "theme": lambda p: p.path("M0 -7Q5 -1 5 2A5<-5 2Q-5 -1 0 -7Z", 1.1, soft=True),
    "sliders": lambda p: (
        p.line("M-7 -4H0M4 -4H7M-7 4H-4M0 4H7"),
        p.ring(2, -4, 2, soft=True),
        p.ring(-2, 4, 2, soft=True),
    ),
}


for name, draw in ICONS.items():
    for end, (box, reach, wide) in SIZES.items():
        pen = Pen(box, reach, wide)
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
