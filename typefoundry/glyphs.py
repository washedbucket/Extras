"""Every glyph of the Cascade typefaces, drawn from scratch as strokes of a pen.

Coordinates are thousandths of an em. A glyph gets a `Pen` that knows its ink box (`L`..`R`), the stem weight and the
family's heights, and draws lines, arcs and filled shapes. The number of contours and points never depends on the
weight, so any weight can be interpolated from the masters.
"""

import math
import unicodedata

# Side bearing classes: a straight stem, a round bowl, a diagonal or open side, none.
STEM, ROUND, OPEN, NONE = 74, 46, 14, 0


class Pen:
    def __init__(self, face, weight, advance, sides):
        self.face = face
        self.cap, self.x, self.asc, self.desc = face["cap"], face["x"], face["asc"], face["desc"]
        stem = face["stem"](weight)
        self.w = stem
        self.h = stem * 0.92
        self.mono = face.get("mono", False)
        squeeze = 0.62 if self.mono else 1.0
        heavy = (stem - 88) * 0.16
        self.L = max(8.0, sides[0] * squeeze - heavy)
        self.R = advance - max(8.0, sides[1] * squeeze - heavy)
        self.adv = advance
        self.floor = None  # lowest ink of the reference glyph, when known
        self.contours = []

    @property
    def mid(self):
        return (self.L + self.R) / 2

    # Outlines. Outer contours run clockwise (negative area with y up), holes the other way.

    def add(self, points, hole=False):
        area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(points, points[1:] + points[:1]))
        if (area > 0) != hole:
            points = [points[0]] + points[1:][::-1]
        self.contours.append(points)

    def poly(self, pts, hole=False):
        self.add([(x, y, True) for x, y in pts], hole)

    def rect(self, x0, y0, x1, y1):
        self.poly([(x0, y0), (x0, y1), (x1, y1), (x1, y0)])

    def half(self, dx, dy):
        """Half the stroke's thickness for a direction: horizontals are a little thinner than verticals."""
        n = math.hypot(dx, dy) or 1
        return math.hypot(self.w * dy / n, self.h * dx / n) / 2

    def line(self, x1, y1, x2, y2, t=None):
        """A straight stroke with square-cut ends, centred on the two points."""
        n = math.hypot(x2 - x1, y2 - y1) or 1
        r = self.half(x2 - x1, y2 - y1) if t is None else t / 2
        ox, oy = -(y2 - y1) / n * r, (x2 - x1) / n * r
        self.poly([(x1 + ox, y1 + oy), (x2 + ox, y2 + oy), (x2 - ox, y2 - oy), (x1 - ox, y1 - oy)])

    def diag(self, x1, y1, x2, y2, t=None):
        """A slanted stroke cut level at both ends; `x1`, `x2` are the centres of the end cuts."""
        t = self.w * 0.98 if t is None else t
        dy = abs(y2 - y1) or 1
        cut = t * math.hypot(x2 - x1, y2 - y1) / dy
        for _ in range(3):
            cut = t * math.hypot(x2 - x1, dy) / dy
        cut = min(cut, t * 1.9) / 2
        self.poly([(x1 - cut, y1), (x2 - cut, y2), (x2 + cut, y2), (x1 + cut, y1)])

    def bar(self, x0, x1, y, align=0):
        """A horizontal stroke: `align` -1 sits on `y`, 1 hangs from it, 0 is centred."""
        h = self.h
        lo = {-1: y, 0: y - h / 2, 1: y - h}[align]
        self.rect(x0, lo, x1, lo + h)

    def stem(self, x, y0, y1, align=0):
        """A vertical stroke: `align` -1 starts at `x`, 1 ends at it, 0 is centred."""
        lo = {-1: x, 0: x - self.w / 2, 1: x - self.w}[align]
        self.rect(lo, y0, lo + self.w, y1)

    def arc_points(self, cx, cy, rx, ry, a0, a1, k, steps=0):
        """Quadratic segments along an ellipse from angle `a0` to `a1` (degrees, anticlockwise positive)."""
        # An angle that changes with the weight needs `steps` given, so every master has the same points.
        steps = steps or max(1, math.ceil(abs(a1 - a0) / 45 - 1e-9))
        step = (a1 - a0) / steps
        pull = 1 / math.cos(math.radians(step) / 2) * k

        def at(a, r=1.0):
            return (cx + rx * r * math.cos(math.radians(a)), cy + ry * r * math.sin(math.radians(a)))

        out = [(*at(a0), True)]
        for i in range(steps):
            out.append((*at(a0 + step * (i + 0.5), pull), False))
            out.append((*at(a0 + step * (i + 1)), True))
        return out

    def arc(self, cx, cy, rx, ry, a0, a1, steps=0):
        """A stroke along an ellipse whose centre line has radii `rx`, `ry`."""
        k = self.face.get("square", 1.012)
        ox, oy = self.w / 2, self.h / 2
        outer = self.arc_points(cx, cy, rx + ox, ry + oy, a0, a1, k, steps)
        inner = self.arc_points(cx, cy, max(rx - ox, 2), max(ry - oy, 2), a1, a0, k, steps)
        self.add(outer + inner)

    def bow(self, x0, y0, x1, y1, a0, a1):
        """An arc given by the outer box of its whole ellipse."""
        self.arc((x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0 - self.w) / 2, (y1 - y0 - self.h) / 2, a0, a1)

    def ring(self, x0, y0, x1, y1):
        k = self.face.get("square", 1.012)
        cx, cy, rx, ry = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2
        self.add(self.arc_points(cx, cy, rx, ry, 0, 360, k)[:-1])
        ix, iy = max(rx - self.w, 2), max(ry - self.h, 2)
        self.add(self.arc_points(cx, cy, ix, iy, 0, 360, k)[:-1], hole=True)

    def dot(self, cx, cy, r=None):
        r = self.w * 0.66 if r is None else r
        if self.face.get("square_dots"):
            self.rect(cx - r * 0.9, cy - r * 0.9, cx + r * 0.9, cy + r * 0.9)
        else:
            self.add(self.arc_points(cx, cy, r, r, 0, 360, 1.0)[:-1])


GLYPHS = {}


def glyph(ch, left=STEM, right=STEM, width=600):
    """Registers a drawing: its side classes and the advance it has when the metrics name none."""

    def register(draw):
        GLYPHS[ch] = (draw, (left, right), width)
        return draw

    return register


def over(p):
    return 11


# Capitals.


@glyph("A", OPEN, OPEN, 690)
def _A(p):
    top = p.cap
    foot = p.w * 0.62
    p.diag(p.L + foot, 0, p.mid - p.w * 0.12, top)
    p.diag(p.R - foot, 0, p.mid + p.w * 0.12, top)
    y = p.cap * p.face.get("a_bar", 0.24)
    inset = (p.mid - p.L - foot) * y / top + foot
    p.bar(p.L + inset, p.R - inset, y, -1)


def bowls_right(p, x, y0, y1, r):
    """The right half of a lobe that leaves a stem at `x`: two straights into a half ellipse ending at `r`."""
    w, h = p.w, p.h
    ry = (y1 - y0 - h) / 2
    rx = min((r - x) - w / 2, ry * 1.08)
    cx, cy = r - w / 2 - rx, (y0 + y1) / 2
    p.rect(x, y1 - h, cx, y1)
    p.rect(x, y0, cx, y0 + h)
    p.arc(cx, cy, rx, ry, -90, 90)


def spurred(p):
    """Where the stem of B and D stands; some faces reach out to its left at top and bottom."""
    if not p.face.get("spurs"):
        return p.L
    x = p.L + p.cap * 0.14
    p.bar(p.L, x + p.w / 2, p.cap, 1)
    p.bar(p.L, x + p.w / 2, 0, -1)
    return x


@glyph("B", STEM, ROUND + 12, 650)
def _B(p):
    x = spurred(p)
    p.stem(x, 0, p.cap, -1)
    bowls_right(p, x, p.cap * 0.52 - p.h / 2, p.cap, p.R - 22)
    bowls_right(p, x, 0, p.cap * 0.52 + p.h / 2, p.R)


@glyph("C", ROUND, ROUND, 730)
def _C(p):
    a = p.face.get("C_open", 38)
    p.bow(p.L, -over(p), p.R + 8, p.cap + over(p), a, 360 - a)


@glyph("D", STEM, ROUND, 720)
def _D(p):
    x = spurred(p)
    p.stem(x, 0, p.cap, -1)
    rx = min((p.R - x) * 0.58, p.R - x - p.w)
    cx = p.R - p.w / 2 - rx
    ry = (p.cap - p.h) / 2
    p.rect(x, p.cap - p.h, cx, p.cap)
    p.rect(x, 0, cx, p.h)
    p.arc(cx, p.cap / 2, rx, ry, -90, 90)


@glyph("E", STEM, ROUND, 600)
def _E(p):
    p.stem(p.L, 0, p.cap, -1)
    p.bar(p.L, p.R, p.cap, 1)
    p.bar(p.L, p.R - 26, p.cap * 0.52)
    p.bar(p.L, p.R, 0, -1)


@glyph("F", STEM, OPEN + 16, 570)
def _F(p):
    p.stem(p.L, 0, p.cap, -1)
    p.bar(p.L, p.R, p.cap, 1)
    p.bar(p.L, p.R - 26, p.cap * 0.47)


@glyph("G", ROUND, STEM, 745)
def _G(p):
    p.bow(p.L, -over(p), p.R + 6, p.cap + over(p), 38, 328)
    p.stem(p.R, p.cap * 0.12, p.cap * 0.47, 1)
    p.bar(p.mid + 10, p.R, p.cap * 0.47, 1)


@glyph("H", STEM, STEM, 740)
def _H(p):
    p.stem(p.L, 0, p.cap, -1)
    p.stem(p.R, 0, p.cap, 1)
    p.bar(p.L, p.R, p.cap * p.face.get("h_bar", 0.51))


def serifs(p, x, y_top, y_bottom, reach):
    p.bar(x - reach, x + reach, y_top, 1)
    p.bar(x - reach, x + reach, y_bottom, -1)


@glyph("I", STEM, STEM, 265)
def _I(p):
    p.stem(p.mid, 0, p.cap)
    if p.mono:
        serifs(p, p.mid, p.cap, 0, (p.R - p.L) * 0.42)


@glyph("J", OPEN + 16, STEM, 560)
def _J(p):
    r = (p.R - p.L - p.w) / 2
    y = p.w / 2 + r * 0.95
    p.stem(p.R, y, p.cap, 1)
    p.bow(p.L, -over(p), p.R, y * 2 + over(p), 188, 360)
    if p.face.get("spurs"):
        p.bar(p.L + (p.R - p.L) * 0.12, p.R, p.cap, 1)


@glyph("K", STEM, OPEN, 660)
def _K(p):
    p.stem(p.L, 0, p.cap, -1)
    p.diag(p.L + p.w * 0.9, p.cap * 0.33, p.R - p.w * 0.6, p.cap)
    p.diag(p.R - p.w * 0.6, 0, p.L + p.w * 1.2 + (p.R - p.L) * 0.2, p.cap * 0.55)


@glyph("L", STEM, OPEN + 10, 560)
def _L(p):
    p.stem(p.L, 0, p.cap, -1)
    p.bar(p.L, p.R, 0, -1)


@glyph("M", STEM, STEM, 900)
def _M(p):
    p.stem(p.L, 0, p.cap, -1)
    p.stem(p.R, 0, p.cap, 1)
    low = p.cap * p.face.get("m_low", 0.3 if p.mono else 0.14)
    p.diag(p.mid, low, p.L + p.w * 0.6, p.cap, p.w * 0.86)
    p.diag(p.mid, low, p.R - p.w * 0.6, p.cap, p.w * 0.86)


@glyph("N", STEM, STEM, 750)
def _N(p):
    p.stem(p.L, 0, p.cap, -1)
    p.stem(p.R, 0, p.cap, 1)
    p.diag(p.R - p.w * 0.55, 0, p.L + p.w * 0.55, p.cap, p.w * 0.92)


@glyph("O", ROUND, ROUND, 765)
def _O(p):
    p.ring(p.L, -over(p), p.R, p.cap + over(p))


@glyph("P", STEM, OPEN + 26, 640)
def _P(p):
    p.stem(p.L, 0, p.cap, -1)
    bowls_right(p, p.L, p.cap * 0.44, p.cap, p.R)


@glyph("Q", ROUND, ROUND, 765)
def _Q(p):
    p.ring(p.L, -over(p), p.R, p.cap + over(p))
    low = -50 if p.floor is None else min(p.floor, -20)
    p.diag(p.R - p.w * 0.35, low, p.mid + p.w * 0.3, p.cap * 0.28)


@glyph("R", STEM, ROUND, 645)
def _R(p):
    p.stem(p.L, 0, p.cap, -1)
    bowls_right(p, p.L, p.cap * 0.44, p.cap, p.R - 8)
    p.diag(p.R - p.w * 0.52, 0, p.mid + p.w * 0.25, p.cap * 0.47)


def s_shape(p, l, r, top):
    """Two facing bowls joined by a spine."""
    o = over(p)
    w, h = p.w, p.h
    mid_y = top * 0.51
    cx = (l + r) / 2
    rx = (r - l - w) / 2
    up = (top + o - mid_y - h / 2) / 2
    down = (mid_y - h / 2 + o) / 2
    cy_up, cy_down = top + o - h / 2 - up, -o + h / 2 + down
    end = p.face.get("s_end", 22)
    p.arc(cx, cy_up, rx * p.face.get("s_top", 0.95), up, end, 273)
    p.arc(cx, cy_down, rx * 1.01, down, end - 180, 93)


@glyph("S", ROUND, ROUND, 645)
def _S(p):
    s_shape(p, p.L, p.R, p.cap)


@glyph("T", OPEN, OPEN, 650)
def _T(p):
    p.stem(p.mid, 0, p.cap)
    p.bar(p.L, p.R, p.cap, 1)


@glyph("U", STEM, STEM, 735)
def _U(p):
    ry = min((p.R - p.L) / 2, p.cap * 0.42)
    y = ry
    p.stem(p.L, y, p.cap, -1)
    p.stem(p.R, y, p.cap, 1)
    p.bow(p.L, -over(p), p.R, 2 * y + over(p), 180, 360)


@glyph("V", OPEN, OPEN, 690)
def _V(p):
    foot = p.w * 0.6
    p.diag(p.mid - p.w * 0.1, 0, p.L + foot, p.cap)
    p.diag(p.mid + p.w * 0.1, 0, p.R - foot, p.cap)


@glyph("W", OPEN, OPEN, 990)
def _W(p):
    t = p.w * 0.88
    span = p.R - p.L
    a, b = p.L + span * p.face.get("w_foot", 0.27), p.R - span * p.face.get("w_foot", 0.27)
    p.diag(a, 0, p.L + t * 0.55, p.cap, t)
    p.diag(a, 0, p.mid, p.cap * p.face.get("W_mid", 0.82), t)
    p.diag(b, 0, p.mid, p.cap * p.face.get("W_mid", 0.82), t)
    p.diag(b, 0, p.R - t * 0.55, p.cap, t)


@glyph("X", OPEN, OPEN, 690)
def _X(p):
    foot = p.w * 0.62
    p.diag(p.L + foot, 0, p.R - foot - 8, p.cap)
    p.diag(p.R - foot, 0, p.L + foot + 8, p.cap)


@glyph("Y", OPEN, OPEN, 680)
def _Y(p):
    foot = p.w * 0.6
    y = p.cap * p.face.get("y_fork", 0.44)
    p.stem(p.mid, 0, y + 30)
    p.diag(p.mid, y, p.L + foot, p.cap)
    p.diag(p.mid, y, p.R - foot, p.cap)


@glyph("Z", OPEN + 30, OPEN + 30, 640)
def _Z(p):
    p.bar(p.L, p.R, p.cap, 1)
    p.bar(p.L, p.R, 0, -1)
    p.diag(p.L + p.w * 0.7, p.h * 0.6, p.R - p.w * 0.7, p.cap - p.h * 0.6, p.w)


# Lower case.


def bowl(p, x0, x1, y0=None, y1=None):
    p.ring(x0, -over(p) if y0 is None else y0, x1, p.x + over(p) if y1 is None else y1)


@glyph("a", ROUND, STEM - 10, 560)
def _a(p):
    o = over(p)
    p.stem(p.R, 0, p.x * 0.66, 1)
    p.bow(p.L + 18, p.x * 0.3, p.R, p.x + o, 0, 160)
    belly = p.x * p.face.get("a_bowl", 0.6)
    p.bow(p.L, -o, p.R + p.w * 0.1, belly, 90, 340)
    p.rect(p.mid - 10, belly - p.h, p.R - p.w / 2, belly)


@glyph("b", STEM, ROUND, 610)
def _b(p):
    p.stem(p.L, 0, p.asc, -1)
    bowl(p, p.L, p.R)


@glyph("c", ROUND, ROUND - 10, 570)
def _c(p):
    a = p.face.get("c_open", 40)
    p.bow(p.L, -over(p), p.R + 10, p.x + over(p), a, 360 - a)


@glyph("d", ROUND, STEM, 610)
def _d(p):
    p.stem(p.R, 0, p.asc, 1)
    bowl(p, p.L, p.R)


@glyph("e", ROUND, ROUND, 585)
def _e(p):
    y = p.x * p.face.get("e_bar", 0.52)
    p.bow(p.L, -over(p), p.R, p.x + over(p), 0, p.face.get("e_end", 318))
    p.bar(p.L + p.w / 2, p.R, y)


@glyph("f", OPEN + 16, OPEN, 370)
def _f(p):
    stem = p.L + (p.R - p.L) * p.face.get("f_stem", 0.36)
    r = (p.R - stem) * p.face.get("f_hook", 0.82)
    top = p.asc + 4
    ry = max(r, p.w)
    p.stem(stem, 0, top - ry)
    p.arc(stem + r, top - ry - p.h / 2 + p.h / 2, r, ry - p.h / 2, 90, 180)
    p.rect(stem + r, top - p.h, p.R, top)
    p.bar(p.L, p.R, p.x - p.face.get("bar_drop", 0), 1)


@glyph("g", ROUND, STEM, 610)
def _g(p):
    o = over(p)
    bowl(p, p.L, p.R)
    low = p.desc - o
    p.stem(p.R, p.desc * 0.35, p.x, 1)
    p.bow(p.L + 30, low, p.R, -p.desc * 0.55 + 20, 200, 360)


def shoulder(p, x0, x1, top):
    """The arch of n, h, m: from the stem at `x0` over to a stem ending at `x1`."""
    o = over(p)
    height = min((x1 - x0) * 1.02, top * 0.9)
    y = top + o - height / 2
    p.bow(x0, y - height / 2, x1, y + height / 2, 0, 180)
    return y


@glyph("h", STEM, STEM, 590)
def _h(p):
    p.stem(p.L, 0, p.asc, -1)
    y = shoulder(p, p.L, p.R, p.x)
    p.stem(p.R, 0, y, 1)


@glyph("i", STEM, STEM, 245)
def _i(p):
    dotless_i(p)
    p.dot(p.mid, p.x + 130 + p.w * 0.2, p.w * 0.64)


@glyph("ı", STEM, STEM, 245)
def dotless_i(p):
    if p.mono:
        x = p.mid + (p.R - p.L) * 0.04
        p.stem(x, 0, p.x)
        p.bar(x - (p.R - p.L) * 0.4, x, p.x, 1)
        p.bar(p.L, p.R, 0, -1)
    else:
        p.stem(p.mid, 0, p.x)


@glyph("j", OPEN, STEM, 245)
def _j(p):
    dotless_j(p)
    if p.mono:
        p.bar(p.L, p.R, p.x, 1)
    p.dot(p.R - p.w / 2, p.x + 130 + p.w * 0.2, p.w * 0.64)


@glyph("ȷ", OPEN, STEM, 245)
def dotless_j(p):
    r = max(min(p.R - p.L, 170), p.w * 2.2)
    y = p.desc + r * 0.6
    p.stem(p.R, y, p.x, 1)
    # A quarter turn and a flat run to the left: a narrow face has no room for the arc to make the hook alone.
    p.bow(p.R - r, p.desc, p.R, y * 2 - p.desc, 270, 360)
    p.rect(p.R - r - p.w * 0.35, p.desc, p.R - r / 2, p.desc + p.h)


@glyph("k", STEM, OPEN, 545)
def _k(p):
    p.stem(p.L, 0, p.asc, -1)
    p.diag(p.L + p.w * 0.9, p.x * p.face.get("k_join", 0.3), p.R - p.w * 0.6, p.x)
    p.diag(p.R - p.w * 0.55, 0, p.L + p.w * 1.1 + (p.R - p.L) * 0.2, p.x * 0.55)


@glyph("l", STEM, STEM, 245)
def _l(p):
    if p.mono:
        x = p.mid + (p.R - p.L) * p.face.get("l_shift", -0.06)
        tail = (p.R - x) * 0.86
        p.stem(x, tail * 0.9, p.asc)
        p.bar(p.L + 20, x, p.asc, 1)
        p.bow(x - p.w / 2, -over(p), x - p.w / 2 + tail * 2, tail * 1.8, 180, 270)
        p.rect(x + tail - p.w / 2, -over(p), p.R, -over(p) + p.h)
    else:
        p.stem(p.mid, 0, p.asc)


@glyph("m", STEM, STEM, 875)
def _m(p):
    p.stem(p.L, 0, p.x, -1)
    mid = p.mid + p.w / 2
    for x0, x1 in ((p.L, mid), (mid - p.w, p.R)):
        y = shoulder(p, x0, x1, p.x)
        p.stem(x1, 0, y, 1)


@glyph("n", STEM, STEM, 590)
def _n(p):
    p.stem(p.L, 0, p.x, -1)
    y = shoulder(p, p.L, p.R, p.x)
    p.stem(p.R, 0, y, 1)


@glyph("o", ROUND, ROUND, 600)
def _o(p):
    bowl(p, p.L, p.R)


@glyph("p", STEM, ROUND, 610)
def _p(p):
    p.stem(p.L, p.desc, p.x, -1)
    bowl(p, p.L, p.R)


@glyph("q", ROUND, STEM, 610)
def _q(p):
    p.stem(p.R, p.desc, p.x, 1)
    bowl(p, p.L, p.R)


@glyph("r", STEM, OPEN, 380)
def _r(p):
    x = p.L + ((p.R - p.L) * 0.22 if p.face.get("r_foot") else 0)
    p.stem(x, 0, p.x, -1)
    top = p.x + over(p)
    ry = p.x * p.face.get("r_drop", 0.3)
    rx = (p.R - x - p.w / 2) * p.face.get("r_reach", 0.86)
    p.arc(x + p.w / 2 + rx, top - p.h / 2 - ry, rx, ry, 72, 180)
    if p.face.get("r_foot"):
        p.bar(p.L, x + p.w + (p.R - p.L) * 0.18, 0, -1)
        p.bar(p.L, x, p.x, 1)


@glyph("s", ROUND - 6, ROUND - 6, 530)
def _s(p):
    s_shape(p, p.L, p.R, p.x)


@glyph("t", OPEN + 14, OPEN, 365)
def _t(p):
    stem = p.L + (p.R - p.L) * p.face.get("t_stem", 0.36)
    r = (p.R - stem) * p.face.get("t_hook", 0.8)
    p.stem(stem, r, p.cap * p.face.get("t_top", 0.93))
    p.arc(stem + r, r, r, r - p.h / 2, 180, 270)
    p.rect(stem + r, 0, p.R, p.h)
    p.bar(p.L, p.R, p.x - p.face.get("bar_drop", 0), 1)


@glyph("u", STEM, STEM, 590)
def _u(p):
    o = over(p)
    height = min((p.R - p.L) * 1.02, p.x * 0.9)
    y = height / 2 - o
    p.stem(p.L, y, p.x, -1)
    p.bow(p.L, -o, p.R, height - o, 180, 360)
    p.stem(p.R, 0, p.x, 1)


@glyph("v", OPEN, OPEN, 560)
def _v(p):
    foot = p.w * 0.58
    p.diag(p.mid - p.w * 0.08, 0, p.L + foot, p.x)
    p.diag(p.mid + p.w * 0.08, 0, p.R - foot, p.x)


@glyph("w", OPEN, OPEN, 820)
def _w(p):
    t = p.w * 0.87
    span = p.R - p.L
    a, b = p.L + span * p.face.get("w_foot", 0.27), p.R - span * p.face.get("w_foot", 0.27)
    p.diag(a, 0, p.L + t * 0.55, p.x, t)
    p.diag(a, 0, p.mid, p.x * p.face.get("w_mid", 0.86), t)
    p.diag(b, 0, p.mid, p.x * p.face.get("w_mid", 0.86), t)
    p.diag(b, 0, p.R - t * 0.55, p.x, t)


@glyph("x", OPEN, OPEN, 545)
def _x(p):
    foot = p.w * 0.6
    p.diag(p.L + foot, 0, p.R - foot - 4, p.x)
    p.diag(p.R - foot, 0, p.L + foot + 4, p.x)


@glyph("y", OPEN, OPEN, 560)
def _y(p):
    if p.face.get("u_y"):
        o = over(p)
        height = min((p.R - p.L) * 1.02, p.x * 0.9)
        y = height / 2 - o
        p.stem(p.L, y, p.x, -1)
        p.bow(p.L, -o, p.R, height - o, 180, 360)
        p.stem(p.R, p.desc, p.x, 1)
        p.bar(p.mid - (p.R - p.L) * 0.2, p.R, p.desc, -1)
        return
    foot = p.w * 0.58
    p.diag(p.mid + p.w * 0.1, 0, p.L + foot, p.x)
    slope = (p.R - foot - p.mid) / p.x
    p.diag(p.mid + slope * p.desc * 0.9, p.desc, p.R - foot, p.x)


@glyph("z", OPEN + 30, OPEN + 30, 540)
def _z(p):
    p.bar(p.L, p.R, p.x, 1)
    p.bar(p.L, p.R, 0, -1)
    p.diag(p.L + p.w * 0.7, p.h * 0.6, p.R - p.w * 0.7, p.x - p.h * 0.6, p.w)


# Letters of their own.


@glyph("ß", STEM, ROUND, 620)
def _sharp_s(p):
    p.stem(p.L, 0, p.asc * 0.72, -1)
    top = p.asc + over(p)
    p.bow(p.L, p.asc * 0.44, p.R - 40, top, 0, 180)
    p.bow(p.mid - (p.R - p.mid), -over(p), p.R, p.asc * 0.55, -110, 90)
    p.rect(p.mid - 40, p.asc * 0.55 - p.h, p.mid + 10, p.asc * 0.55)


@glyph("æ", ROUND, ROUND, 930)
def _ae(p):
    o = over(p)
    mid = p.mid + 10
    y = p.x * 0.52
    p.bow(p.L + 14, p.x * 0.3, mid + p.w / 2, p.x + o, 0, 160)
    p.bow(p.L, -o, mid + p.w, p.x * 0.6, 90, 340)
    p.stem(mid, p.x * 0.2, p.x * 0.66)
    p.bow(mid - p.w / 2, -o, p.R, p.x + o, 0, 318)
    p.bar(mid, p.R, y)


@glyph("œ", ROUND, ROUND, 990)
def _oe(p):
    mid = p.mid + 6
    bowl(p, p.L, mid + p.w / 2)
    p.bow(mid - p.w / 2, -over(p), p.R, p.x + over(p), 0, 318)
    p.bar(mid, p.R, p.x * 0.52)


@glyph("Æ", OPEN, ROUND, 1000)
def _AE(p):
    x = p.mid + 20
    p.diag(p.L + p.w * 0.6, 0, x, p.cap)
    p.stem(x, 0, p.cap)
    p.bar(x, p.R, p.cap, 1)
    p.bar(x, p.R - 30, p.cap * 0.52)
    p.bar(x, p.R, 0, -1)
    p.bar(p.L + (x - p.L) * 0.32, x, p.cap * 0.26, -1)


@glyph("Œ", ROUND, ROUND, 1050)
def _OE(p):
    x = p.mid + 20
    p.bow(p.L, -over(p), x + (x - p.L), p.cap + over(p), 90, 270)
    p.stem(x, 0, p.cap)
    p.bar(x, p.R, p.cap, 1)
    p.bar(x, p.R - 30, p.cap * 0.52)
    p.bar(x, p.R, 0, -1)


@glyph("ø", ROUND, ROUND, 600)
def _o_slash(p):
    bowl(p, p.L, p.R)
    p.line(p.L + 10, -over(p) - 16, p.R - 10, p.x + 26, p.w * 0.8)


@glyph("Ø", ROUND, ROUND, 765)
def _O_slash(p):
    _O(p)
    p.line(p.L + 20, -26, p.R - 20, p.cap + 26, p.w * 0.85)


@glyph("đ", ROUND, STEM, 610)
def _d_bar(p):
    _d(p)
    p.bar(p.R - p.w - 120, min(p.R + 40, p.adv), (p.x + p.asc) / 2)


@glyph("Đ", STEM, ROUND, 730)
def _D_bar(p):
    _D(p)
    p.bar(max(p.L - 50, 0), p.L + p.w + 130, p.cap * 0.51)


GLYPHS["Ð"] = GLYPHS["Đ"]


@glyph("ħ", STEM, STEM, 590)
def _h_bar(p):
    _h(p)
    p.bar(max(p.L - 40, 0), p.L + p.w + 110, (p.x + p.asc) / 2 + 10)


@glyph("Ħ", STEM, STEM, 740)
def _H_bar(p):
    _H(p)
    p.bar(max(p.L - 45, 0), min(p.R + 45, p.adv), p.cap * 0.76)


@glyph("ł", OPEN, OPEN, 290)
def _l_slash(p):
    p.stem(p.mid, 0, p.asc)
    p.line(p.L, p.asc * 0.4, p.R, p.asc * 0.62, p.w * 0.72)


@glyph("Ł", STEM, OPEN, 570)
def _L_slash(p):
    _L(p)
    p.line(max(p.L - 45, 0), p.cap * 0.34, p.L + p.w + 140, p.cap * 0.6, p.w * 0.75)


@glyph("þ", STEM, ROUND, 610)
def _thorn(p):
    p.stem(p.L, p.desc, p.asc, -1)
    bowl(p, p.L, p.R)


@glyph("Þ", STEM, ROUND, 650)
def _Thorn(p):
    p.stem(p.L, 0, p.cap, -1)
    bowls_right(p, p.L, p.cap * 0.2, p.cap * 0.78, p.R)


@glyph("ð", ROUND, ROUND, 600)
def _eth(p):
    bowl(p, p.L, p.R)
    p.bow(p.L - (p.R - p.L) * 0.2, p.x * 0.4, p.R, p.asc + 10, 0, 70)
    p.line(p.mid - 90, p.asc - 130, p.mid + 130, p.asc - 20, p.w * 0.75)


@glyph("ŋ", STEM, STEM, 590)
def _eng(p):
    p.stem(p.L, 0, p.x, -1)
    y = shoulder(p, p.L, p.R, p.x)
    p.stem(p.R, p.desc * 0.4, y, 1)
    p.bow(p.R - 190, p.desc, p.R, -p.desc * 0.2, 250, 360)


@glyph("Ŋ", STEM, STEM, 750)
def _Eng(p):
    _N(p)
    p.stem(p.R, p.desc * 0.4, 0, 1)
    p.bow(p.R - 190, p.desc, p.R, -p.desc * 0.2, 250, 360)


# Figures. They share one width, so columns line up.


@glyph("0", ROUND, ROUND, 640)
def _0(p):
    p.ring(p.L, -over(p), p.R, p.cap + over(p))
    if p.mono:
        p.line(p.mid - (p.R - p.L) * 0.16, p.cap * 0.34, p.mid + (p.R - p.L) * 0.16, p.cap * 0.66, p.w * 0.7)


@glyph("1", OPEN + 46, STEM, 460)
def _1(p):
    x = (p.mid + p.w * 0.6) if p.mono else p.R
    if p.mono:
        p.stem(x - p.w / 2, 0, p.cap)
        p.bar(p.L, p.R, 0, -1)
        p.diag(p.L + p.w * 0.6, p.cap * 0.74, x - p.w * 0.75, p.cap, p.w * 0.82)
    else:
        p.stem(x, 0, p.cap, 1)
        p.diag(p.L + p.w * 0.6, p.cap * 0.73, p.R - p.w * 0.8, p.cap, p.w * 0.85)


@glyph("2", ROUND, ROUND, 610)
def _2(p):
    o = over(p)
    ry = p.cap * p.face.get("two_ry", 0.29)
    p.bow(p.L + 6, p.cap + o - 2 * ry - p.h, p.R, p.cap + o, -38, 165)
    rx = (p.R - p.L - 6 - p.w) / 2
    cx = p.L + 6 + p.w / 2 + rx
    cy = p.cap + o - p.h / 2 - ry
    x = cx + rx * math.cos(math.radians(-38))
    y = cy + ry * math.sin(math.radians(-38))
    p.diag(p.L + p.w * 0.72, p.h * 0.7, x, y, p.w)
    p.bar(p.L, p.R, 0, -1)


@glyph("3", ROUND, ROUND, 640)
def _3(p):
    o = over(p)
    split = p.cap * 0.52
    if p.face.get("flat3"):
        p.bar(p.L + 20, p.R - 16, p.cap, 1)
        p.diag(p.mid - 10, split, p.R - 16 - p.w / 2, p.cap - p.h / 2, p.w)
        p.bow(p.L, -o, p.R, split + p.h / 2, -155, 90)
        p.rect(p.mid - 90, split - p.h / 2, p.mid + 20, split + p.h / 2)
        return
    p.bow(p.L + 16, split - p.h / 2, p.R - 16, p.cap + o, -90, 155)
    p.bow(p.L, -o, p.R, split + p.h / 2, -155, 90)
    p.rect(p.mid - 90, split - p.h / 2, p.mid + 20, split + p.h / 2)


@glyph("4", OPEN + 30, OPEN + 40, 650)
def _4(p):
    x = p.R - (p.R - p.L) * p.face.get("four_x", 0.2)
    y = p.cap * p.face.get("four_y", 0.2)
    p.stem(x, 0, p.cap)
    p.bar(p.L, p.R, y)
    p.diag(p.L + p.w * 0.6, y, x - p.w * 0.1, p.cap, p.w * 0.9)


@glyph("5", ROUND, ROUND, 620)
def _5(p):
    o = over(p)
    p.bar(p.L + 30, p.R - 14, p.cap, 1)
    p.diag(p.L + 14 + p.w / 2, p.cap * 0.46, p.L + 34 + p.w / 2, p.cap, p.w * 0.96)
    p.bow(p.L, -o, p.R, p.cap * 0.62, -152, 138)


@glyph("6", ROUND, ROUND, 630)
def _6(p):
    o = over(p)
    p.ring(p.L, -o, p.R, p.cap * 0.63)
    p.bow(p.L, -o, p.R + 14, p.cap + o, 48, 180)
    p.stem(p.L, p.cap * 0.3, (p.cap + o) / 2 - o / 2, -1)


@glyph("7", OPEN + 30, OPEN + 30, 570)
def _7(p):
    p.bar(p.L, p.R, p.cap, 1)
    p.diag(p.L + (p.R - p.L) * p.face.get("seven_x", 0.28), 0, p.R - p.w * 0.66, p.cap - p.h * 0.5, p.w)


@glyph("8", ROUND, ROUND, 630)
def _8(p):
    o = over(p)
    split = p.cap * 0.52
    p.ring(p.L + 20, split - p.h / 2, p.R - 20, p.cap + o)
    p.ring(p.L, -o, p.R, split + p.h / 2)


@glyph("9", ROUND, ROUND, 630)
def _9(p):
    o = over(p)
    p.ring(p.L, p.cap * 0.37, p.R, p.cap + o)
    p.bow(p.L - 14, -o, p.R, p.cap + o, 228, 360)
    p.stem(p.R, (p.cap + o) / 2 - o / 2, p.cap * 0.7, 1)


# Punctuation and symbols.


def tail(p, x, y):
    """A comma's shape with its dot at `x`, `y`."""
    r = p.w * 0.66
    p.dot(x, y, r)
    p.poly([(x - r * 0.1, y - r), (x + r, y - r * 0.2), (x - r * 0.2, y - r * 2.7), (x - r, y - r * 2.7)])


@glyph(".", STEM - 14, STEM - 14, 270)
def _period(p):
    p.dot(p.mid, p.w * 0.62)


@glyph(",", STEM - 20, STEM - 20, 270)
def _comma(p):
    tail(p, p.mid, p.w * 0.62)


@glyph(":", STEM - 14, STEM - 14, 270)
def _colon(p):
    p.dot(p.mid, p.w * 0.62)
    p.dot(p.mid, p.x - p.w * 0.62)


@glyph(";", STEM - 20, STEM - 20, 270)
def _semicolon(p):
    tail(p, p.mid, p.w * 0.62)
    p.dot(p.mid, p.x - p.w * 0.62)


@glyph("!", STEM, STEM, 290)
def _exclam(p):
    p.poly([(p.mid - p.w * 0.55, p.cap), (p.mid + p.w * 0.55, p.cap), (p.mid + p.w * 0.36, p.cap * 0.28),
            (p.mid - p.w * 0.36, p.cap * 0.28)])
    p.dot(p.mid, p.w * 0.66)


@glyph("?", ROUND, ROUND, 500)
def _question(p):
    o = over(p)
    p.bow(p.L, p.cap * 0.46, p.R, p.cap + o, -80, 165)
    p.stem(p.mid + p.w * 0.2, p.cap * 0.27, p.cap * 0.5)
    p.dot(p.mid + p.w * 0.2, p.w * 0.66)


def quote_marks(p, count, low, closing):
    r = p.w * 0.58
    y = r if low else p.cap - r * 1.2
    xs = [p.mid] if count == 1 else [p.L + r, p.R - r]
    for x in xs:
        if closing:
            tail(p, x, y)
        else:
            p.dot(x, y - r * 1.4, r * 1.14)
            p.poly([(x - r, y - r * 1.4), (x + r * 0.1, y - r * 0.4), (x + r, y + r * 1.3), (x + r * 0.2, y + r * 1.3)])


for _ch, _count, _low, _closing in (("‘", 1, False, False), ("’", 1, False, True), ("‚", 1, True, True),
                                    ("“", 2, False, False), ("”", 2, False, True), ("„", 2, True, True)):
    glyph(_ch, 36, 36, 250 if _count == 1 else 440)(
        lambda p, c=_count, lo=_low, cl=_closing: quote_marks(p, c, lo, cl))


@glyph("'", 60, 60, 260)
def _apostrophe(p):
    p.rect(p.mid - p.w * 0.45, p.cap * 0.67, p.mid + p.w * 0.45, p.cap + 10)


@glyph('"', 60, 60, 430)
def _quote(p):
    for x in (p.L + p.w * 0.45, p.R - p.w * 0.45):
        p.rect(x - p.w * 0.45, p.cap * 0.67, x + p.w * 0.45, p.cap + 10)


@glyph("`", 60, 60, 350)
def _grave_sign(p):
    p.line(p.mid - 70, p.asc, p.mid + 50, p.asc - 140, p.w * 0.85)


def dash(p, x0, x1, y):
    p.bar(x0, x1, y)


@glyph("-", 50, 50, 460)
def _hyphen(p):
    dash(p, p.L, p.R, p.x * 0.55)


GLYPHS["‐"] = GLYPHS["‑"] = GLYPHS["-"]


@glyph("–", 20, 20, 660)
def _en_dash(p):
    dash(p, p.L, p.R, p.x * 0.55)


@glyph("—", 0, 0, 900)
def _em_dash(p):
    dash(p, p.L, p.R, p.x * 0.55)


GLYPHS["―"] = GLYPHS["—"]


@glyph("_", 0, 0, 460)
def _underscore(p):
    p.rect(p.L, -120, p.R, -120 + p.h)


@glyph("+", 50, 50, 660)
def _plus(p):
    y = p.cap * 0.45
    r = (p.R - p.L) / 2
    p.bar(p.L, p.R, y)
    p.stem(p.mid, y - r, y + r)


@glyph("−", 50, 50, 660)
def _minus(p):
    p.bar(p.L, p.R, p.cap * 0.45)


@glyph("=", 50, 50, 660)
def _equal(p):
    for y in (p.cap * 0.31, p.cap * 0.59):
        p.bar(p.L, p.R, y)


@glyph("≠", 50, 50, 660)
def _not_equal(p):
    _equal(p)
    p.line(p.mid - 110, p.cap * 0.1, p.mid + 110, p.cap * 0.8, p.w * 0.8)


@glyph("≈", 50, 50, 660)
def _approx(p):
    for y in (p.cap * 0.33, p.cap * 0.6):
        wave(p, p.L, p.R, y)


@glyph("±", 50, 50, 660)
def _plus_minus(p):
    y = p.cap * 0.53
    r = (p.R - p.L) * 0.42
    p.bar(p.L, p.R, y)
    p.stem(p.mid, y - r, y + r)
    p.bar(p.L, p.R, 0, -1)


@glyph("×", 70, 70, 620)
def _times(p):
    y, r = p.cap * 0.45, (p.R - p.L) / 2 - p.w * 0.25
    p.line(p.mid - r, y - r, p.mid + r, y + r, p.w * 0.92)
    p.line(p.mid - r, y + r, p.mid + r, y - r, p.w * 0.92)


GLYPHS["✕"] = GLYPHS["✗"] = GLYPHS["×"]


@glyph("÷", 50, 50, 660)
def _divide(p):
    y = p.cap * 0.45
    p.bar(p.L, p.R, y)
    p.dot(p.mid, y - 160)
    p.dot(p.mid, y + 160)


def chevron(p, x0, x1, y, r, pointing):
    """A `<` (`pointing` -1) or `>` (1) shape between `x0` and `x1`."""
    tip, open_end = (x0, x1) if pointing < 0 else (x1, x0)
    t = p.w * 0.94
    p.line(open_end, y + r, tip, y, t)
    p.line(tip, y, open_end, y - r, t)


@glyph("<", 60, 60, 650)
def _less(p):
    chevron(p, p.L, p.R, p.cap * 0.45, p.cap * 0.3, -1)


@glyph(">", 60, 60, 650)
def _greater(p):
    chevron(p, p.L, p.R, p.cap * 0.45, p.cap * 0.3, 1)


@glyph("≤", 60, 60, 650)
def _less_equal(p):
    chevron(p, p.L, p.R, p.cap * 0.54, p.cap * 0.26, -1)
    p.bar(p.L, p.R, 0, -1)


@glyph("≥", 60, 60, 650)
def _greater_equal(p):
    chevron(p, p.L, p.R, p.cap * 0.54, p.cap * 0.26, 1)
    p.bar(p.L, p.R, 0, -1)


def angle_quotes(p, count, pointing):
    y = p.x * 0.52
    if count == 1:
        chevron(p, p.L, p.R, y, p.x * 0.34, pointing)
    else:
        half = (p.R - p.L) * 0.44
        chevron(p, p.L, p.L + half, y, p.x * 0.34, pointing)
        chevron(p, p.R - half, p.R, y, p.x * 0.34, pointing)


for _ch, _count, _way in (("‹", 1, -1), ("›", 1, 1), ("«", 2, -1), ("»", 2, 1)):
    glyph(_ch, 46, 46, 340 if _count == 1 else 560)(lambda p, c=_count, w=_way: angle_quotes(p, c, w))


@glyph("/", 8, 8, 360)
def _slash(p):
    p.diag(p.L + p.w / 2, -70, p.R - p.w / 2, p.cap + 40, p.w * 0.9)


@glyph("\\", 8, 8, 360)
def _backslash(p):
    p.diag(p.R - p.w / 2, -70, p.L + p.w / 2, p.cap + 40, p.w * 0.9)


@glyph("|", STEM, STEM, 330)
def _pipe(p):
    p.stem(p.mid, p.desc * 0.8, p.asc + 30)


@glyph("¦", STEM, STEM, 330)
def _broken_bar(p):
    p.stem(p.mid, p.desc * 0.8, p.cap * 0.26)
    p.stem(p.mid, p.cap * 0.5, p.asc + 30)


def paren(p, side):
    """A shallow arc; its sagitta stays narrow in wide cells."""
    deep = min(p.R - p.L, 210)
    rx = deep * 1.5
    mid = (p.asc + p.desc * 0.7) / 2
    ry = (p.asc - p.desc * 0.7) / 2 + 60
    reach = math.degrees(math.acos(max(min(1 - (deep - p.w / 2) / rx, 1), -1)))
    x = p.mid + side * (deep - p.w) / 2
    if side < 0:
        p.arc(x + rx, mid, rx, ry, 180 - reach, 180 + reach, 2)
    else:
        p.arc(x - rx, mid, rx, ry, -reach, reach, 2)


glyph("(", 62, 30, 360)(lambda p: paren(p, -1))
glyph(")", 30, 62, 360)(lambda p: paren(p, 1))


def bracket(p, side):
    lo, hi = p.desc * 0.7, p.asc + 30
    x = p.L if side < 0 else p.R
    p.stem(x, lo, hi, -1 if side < 0 else 1)
    p.bar(p.L, p.R, hi, 1)
    p.bar(p.L, p.R, lo, -1)


glyph("[", 80, 40, 360)(lambda p: bracket(p, -1))
glyph("]", 40, 80, 360)(lambda p: bracket(p, 1))


def brace(p, side):
    lo, hi = p.desc * 0.7, p.asc + 30
    mid = (lo + hi) / 2
    stem = p.mid
    end, point = (p.R, p.L) if side < 0 else (p.L, p.R)
    r = min(abs(end - stem), 130)
    for y, half_way, turn in ((hi, mid, -1), (lo, mid, 1)):
        p.line(end, y + turn * p.h / 2, stem - side * r * 0.9, y + turn * p.h / 2, p.h)
        p.arc(stem - side * r, y + turn * (p.h / 2 + r), r, r, *((90, 180) if (side < 0 and turn < 0) else
              (180, 270) if side < 0 else (0, 90) if turn < 0 else (270, 360)))
        p.stem(stem, *sorted((y + turn * (p.h / 2 + r), half_way - turn * r)))
        centre = (stem + side * r, half_way - turn * r)
        angles = (270, 360) if (side < 0 and turn < 0) else (0, 90) if side < 0 else (180, 270) if turn < 0 else (90, 180)
        p.arc(*centre, r, r - p.h / 2, *angles)
    p.bar(*sorted((point, stem + side * r * 0.9)), mid)


glyph("{", 50, 40, 380)(lambda p: brace(p, -1))
glyph("}", 40, 50, 380)(lambda p: brace(p, 1))


@glyph("*", 40, 40, 500)
def _asterisk(p):
    r = (p.R - p.L) / 2
    cy = p.cap - r
    for a in p.face.get("star", (90, 162, 234, 306, 18)):
        p.line(p.mid, cy, p.mid + r * math.cos(math.radians(a)), cy + r * math.sin(math.radians(a)), p.w * 0.78)


@glyph("#", 30, 30, 650)
def _number(p):
    span = p.R - p.L
    for x in (p.L + span * 0.3, p.L + span * 0.68):
        p.diag(x - 34, 0, x + 34, p.cap, p.w * 0.84)
    for y in (p.cap * 0.32, p.cap * 0.66):
        p.bar(p.L, p.R, y)


@glyph("$", ROUND, ROUND, 640)
def _dollar(p):
    s_shape(p, p.L, p.R, p.cap)
    if p.face.get("dollar_through"):
        p.stem(p.mid, -110, p.cap + 100)
    else:
        p.stem(p.mid, -110, 20)
        p.stem(p.mid, p.cap - 20, p.cap + 100)


@glyph("¢", ROUND, ROUND, 600)
def _cent(p):
    _c(p)
    p.line(p.mid - 60, -90, p.mid + 60, p.x + 90, p.w * 0.8)


@glyph("£", ROUND, ROUND, 640)
def _pound(p):
    x = p.L + (p.R - p.L) * 0.27
    top = p.cap + over(p)
    p.bow(x - p.w / 2, top - 330, p.R, top, 20, 180)
    p.stem(x, 0, top - 165)
    p.bar(p.L, p.R, 0, -1)
    p.bar(p.L, p.mid + 80, p.cap * 0.46)


@glyph("€", 30, ROUND, 660)
def _euro(p):
    p.bow(p.L + 50, -over(p), p.R + 10, p.cap + over(p), 40, 320)
    for y in (p.cap * 0.4, p.cap * 0.6):
        p.bar(p.L, p.mid + 60, y)


@glyph("¥", OPEN, OPEN, 680)
def _yen(p):
    _Y(p)
    for y in (p.cap * 0.18, p.cap * 0.36):
        p.bar(p.L + 90, p.R - 90, y)


@glyph("₺", STEM, ROUND, 640)
def _lira(p):
    x = p.L + (p.R - p.L) * 0.24
    r = p.R - x - p.w / 2
    p.stem(x, 0, p.cap)
    p.bow(x - r - p.w / 2 + 0.0, -over(p), p.R, p.cap * 0.66, -90, 0)
    p.rect(x, -over(p), x + 30, -over(p) + p.h)
    for y in (p.cap * 0.42, p.cap * 0.62):
        p.line(p.L, y, x + (p.R - p.L) * 0.34, y + p.cap * 0.14, p.w * 0.78)


@glyph("%", 30, 30, 800)
def _percent(p):
    span = p.R - p.L
    d = min(span * 0.42, p.cap * 0.46)
    thin = p.face["stem"](400) * 0.2
    keep, p.w, p.h = (p.w, p.h), p.w * 0.82, p.h * 0.8
    p.ring(p.L, p.cap - d - thin * 0.5, p.L + d, p.cap + over(p))
    p.ring(p.R - d, -over(p), p.R, d + thin * 0.5)
    p.w, p.h = keep
    p.diag(p.L + span * 0.2, 0, p.R - span * 0.2, p.cap, p.w * 0.82)


@glyph("‰", 30, 30, 1100)
def _per_mille(p):
    span = p.R - p.L
    d = min(span * 0.3, p.cap * 0.44)
    keep, p.w, p.h = (p.w, p.h), p.w * 0.78, p.h * 0.76
    p.ring(p.L, p.cap - d, p.L + d, p.cap + over(p))
    p.ring(p.R - d * 2 - 30, -over(p), p.R - d - 30, d)
    p.ring(p.R - d, -over(p), p.R, d)
    p.w, p.h = keep
    p.diag(p.L + span * 0.14, 0, p.L + span * 0.56, p.cap, p.w * 0.8)


@glyph("&", ROUND, 20, 660)
def _ampersand(p):
    o = over(p)
    span = p.R - p.L
    p.ring(p.L + span * 0.13, p.cap * 0.52, p.L + span * 0.66, p.cap + o)
    p.bow(p.L, -o, p.L + span * 0.8, p.cap * 0.58, 100, 335)
    p.diag(p.R - p.w * 0.5, 0, p.L + span * 0.3, p.cap * 0.62)
    p.line(p.L + span * 0.68, p.cap * 0.14, p.R - p.w * 0.3, p.cap * 0.44, p.w * 0.9)


@glyph("@", 40, 40, 960)
def _at(p):
    keep, p.w, p.h = (p.w, p.h), p.w * 0.72, p.h * 0.72
    lo, hi = p.desc * 0.66, p.cap
    cx, cy = p.mid, (lo + hi) / 2
    rx, ry = (p.R - p.L) / 2, (hi - lo) / 2
    p.arc(cx, cy, rx - p.w / 2, ry - p.h / 2, 0, 310)
    inner = rx * 0.48
    p.ring(cx - inner, cy - inner * 1.05, cx + inner * 0.8, cy + inner * 1.05)
    p.stem(cx + inner * 0.8, cy - inner * 0.7, cy + inner, 1)
    p.bow(cx + inner * 0.8 - p.w, cy - inner * 1.05, p.R, cy + inner * 0.2, 180, 360)
    p.w, p.h = keep


@glyph("^", 40, 40, 480)
def _caret(p):
    top = p.cap + 10
    p.diag(p.L + p.w * 0.5, top - 260, p.mid, top, p.w * 0.85)
    p.diag(p.R - p.w * 0.5, top - 260, p.mid, top, p.w * 0.85)


def wave(p, x0, x1, y):
    quarter = (x1 - x0) / 4
    keep, p.w, p.h = (p.w, p.h), p.w * 0.9, p.h * 0.9
    p.arc(x0 + quarter * 1.05, y - 22, quarter - p.w * 0.1, 62, 35, 150)
    p.line(x0 + quarter * 1.72, y + 16, x0 + quarter * 2.28, y - 16, p.h)
    p.arc(x0 + quarter * 2.95, y + 22, quarter - p.w * 0.1, 62, 215, 330)
    p.w, p.h = keep


@glyph("~", 40, 40, 660)
def _tilde_sign(p):
    wave(p, p.L, p.R, p.cap * 0.45)


@glyph("°", 40, 40, 420)
def _degree(p):
    d = p.R - p.L
    keep, p.w, p.h = (p.w, p.h), p.w * 0.8, p.h * 0.8
    p.ring(p.L, p.cap - d, p.R, p.cap + over(p))
    p.w, p.h = keep


@glyph("·", STEM, STEM, 280)
def _middle_dot(p):
    p.dot(p.mid, p.x * 0.55)


@glyph("•", 80, 80, 500)
def _bullet(p):
    p.add(p.arc_points(p.mid, p.x * 0.6, 120 + p.w * 0.2, 120 + p.w * 0.2, 0, 360, 1.0)[:-1])


@glyph("…", 60, 60, 800)
def _ellipsis(p):
    r = p.w * 0.62
    for x in (p.L + r, p.mid, p.R - r):
        p.dot(x, p.w * 0.62)


def arrow(p, angle):
    """An arrow through the middle of the box pointing at `angle` degrees."""
    cx, cy = p.mid, p.cap * 0.45
    length = (p.R - p.L) / 2
    ux, uy = math.cos(math.radians(angle)), math.sin(math.radians(angle))
    tip = (cx + ux * length, cy + uy * length)
    p.line(cx - ux * length, cy - uy * length, tip[0] - ux * p.w, tip[1] - uy * p.w, p.w * 0.86)
    head = max(length * 0.66, p.w * 2)
    base = (tip[0] - ux * head, tip[1] - uy * head)
    p.poly([tip, (base[0] - uy * head * 0.72, base[1] + ux * head * 0.72), (base[0] - uy * head * 0.36,
            base[1] + ux * head * 0.36), (tip[0] - ux * p.w * 1.4, tip[1] - uy * p.w * 1.4),
            (base[0] + uy * head * 0.36, base[1] - ux * head * 0.36),
            (base[0] + uy * head * 0.72, base[1] - ux * head * 0.72)])


for _ch, _angle in (("←", 180), ("↑", 90), ("→", 0), ("↓", 270), ("↗", 45), ("↖", 135), ("↘", 315), ("↙", 225)):
    glyph(_ch, 40, 40, 780)(lambda p, a=_angle: arrow(p, a))


@glyph("✓", 40, 40, 700)
def _check(p):
    elbow = p.L + (p.R - p.L) * 0.34
    p.line(p.L, p.cap * 0.42, elbow + p.w * 0.2, p.cap * 0.08, p.w)
    p.line(elbow - p.w * 0.2, p.cap * 0.08, p.R, p.cap * 0.82, p.w)


GLYPHS["✔"] = GLYPHS["✓"]


def shape(p, sides, start, filled, scale=1.0):
    cy = p.cap * 0.45
    r = (p.R - p.L) / 2 * scale
    def ring_of(radius):
        return [(p.mid + radius * math.cos(math.radians(start + 360 * i / sides)),
                 cy + radius * math.sin(math.radians(start + 360 * i / sides))) for i in range(sides)]
    p.poly(ring_of(r))
    if not filled:
        p.poly(ring_of(max(r - p.w * (1.2 if sides < 8 else 1.0), 2)), hole=True)


for _ch, _sides, _start, _filled, _scale in (("■", 4, 45, True, 1.2), ("□", 4, 45, False, 1.2), ("▲", 3, 90, True, 1.1),
                                              ("▼", 3, 270, True, 1.1), ("▶", 3, 0, True, 1.1), ("◀", 3, 180, True, 1.1),
                                              ("▸", 3, 0, True, 0.75), ("▾", 3, 270, True, 0.75), ("◆", 4, 0, True, 1.1),
                                              ("●", 24, 0, True, 1.0), ("○", 24, 0, False, 1.0)):
    glyph(_ch, 60, 60, 700)(lambda p, n=_sides, s=_start, f=_filled, k=_scale: shape(p, n, s, f, k))


@glyph("⌘", 40, 40, 820)
def _command(p):
    span = min(p.R - p.L, p.cap)
    x0, x1 = p.mid - span / 2, p.mid + span / 2
    y0, y1 = p.cap / 2 - span / 2, p.cap / 2 + span / 2
    d = span * 0.36
    keep, p.w, p.h = (p.w, p.h), p.w * 0.7, p.h * 0.7
    for ax, ay, a0, a1 in ((x0, y1 - d, 0, 270), (x1 - d, y1 - d, -90, 180), (x1 - d, y0, -180, 90), (x0, y0, 90, 360)):
        p.bow(ax, ay, ax + d, ay + d, a0, a1)
    for x in (x0 + d - p.w / 2, x1 - d + p.w / 2):
        p.stem(x, y0 + d / 2, y1 - d / 2)
    for y in (y0 + d - p.h / 2, y1 - d + p.h / 2):
        p.bar(x0 + d / 2, x1 - d / 2, y)
    p.w, p.h = keep


@glyph("§", ROUND, ROUND, 520)
def _section(p):
    keep, p.w, p.h = (p.w, p.h), p.w * 0.7, p.h * 0.7
    s_shape(p, p.L, p.R, p.cap)
    p.ring(p.L + 20, p.cap * 0.3, p.R - 20, p.cap * 0.72)
    p.w, p.h = keep


@glyph("¶", 40, STEM, 580)
def _pilcrow(p):
    p.stem(p.R, -100, p.cap, 1)
    p.stem(p.R - 150, -100, p.cap, 1)
    p.bar(p.R - 210, p.R, p.cap, 1)
    p.add(p.arc_points(p.R - 210, p.cap * 0.73, p.R - 210 - p.L, p.cap * 0.27, 90, 270, 1.012))


def circled(p, draw):
    d = p.R - p.L
    cy = p.cap / 2
    keep, p.w, p.h = (p.w, p.h), p.w * 0.6, p.h * 0.6
    p.ring(p.L, cy - d / 2, p.R, cy + d / 2)
    draw(p, d, cy)
    p.w, p.h = keep


@glyph("©", 30, 30, 800)
def _copyright(p):
    circled(p, lambda p, d, cy: p.bow(p.mid - d * 0.22, cy - d * 0.25, p.mid + d * 0.24, cy + d * 0.25, 45, 315))


@glyph("®", 30, 30, 800)
def _registered(p):
    def inner(p, d, cy):
        x = p.mid - d * 0.12
        p.stem(x, cy - d * 0.25, cy + d * 0.25)
        bowls_right(p, x, cy, cy + d * 0.25, p.mid + d * 0.22)
        p.line(p.mid, cy, p.mid + d * 0.18, cy - d * 0.25, p.w)

    circled(p, inner)


@glyph("™", 30, 30, 880)
def _trademark(p):
    keep, p.w, p.h = (p.w, p.h), p.w * 0.68, p.h * 0.68
    top, low = p.cap, p.cap - 300
    span = p.R - p.L
    p.bar(p.L, p.L + span * 0.36, top, 1)
    p.stem(p.L + span * 0.18, low, top)
    a = p.L + span * 0.46
    p.stem(a, low, top, -1)
    p.stem(p.R, low, top, 1)
    p.diag((a + p.R) / 2, top - 190, a + p.w, top, p.w)
    p.diag((a + p.R) / 2, top - 190, p.R - p.w, top, p.w)
    p.w, p.h = keep


@glyph("µ", STEM, STEM, 600)
def _micro(p):
    _u(p)
    p.stem(p.L, p.desc, p.x * 0.4, -1)


GLYPHS["μ"] = GLYPHS["µ"]


@glyph("¬", 60, 60, 660)
def _not(p):
    p.bar(p.L, p.R, p.cap * 0.45)
    p.stem(p.R, p.cap * 0.2, p.cap * 0.45, 1)


@glyph("∞", 40, 40, 900)
def _infinity(p):
    y, r = p.cap * 0.42, (p.R - p.L) / 2
    p.ring(p.L, y - r * 0.55, p.mid + p.w / 2, y + r * 0.55)
    p.ring(p.mid - p.w / 2, y - r * 0.55, p.R, y + r * 0.55)


@glyph("¡", STEM, STEM, 290)
def _inverted_exclam(p):
    p.poly([(p.mid - p.w * 0.36, p.x * 0.7), (p.mid + p.w * 0.36, p.x * 0.7), (p.mid + p.w * 0.55, p.desc),
            (p.mid - p.w * 0.55, p.desc)])
    p.dot(p.mid, p.x - p.w * 0.66)


@glyph("¿", ROUND, ROUND, 500)
def _inverted_question(p):
    o = over(p)
    p.bow(p.L, p.desc - o, p.R, p.desc + p.cap * 0.54, 100, 345)
    p.stem(p.mid - p.w * 0.2, p.x - p.cap * 0.5 - 0.0 + p.x * 0.0, p.x - p.cap * 0.27)
    p.dot(p.mid - p.w * 0.2, p.x - p.w * 0.66)


def small_figure(p, draw, raise_by):
    """Draws a figure at three fifths of its size, `raise_by` above the baseline."""
    first = len(p.contours)
    keep = (p.L, p.R, p.w, p.h, p.cap)
    width = p.R - p.L
    mid = p.mid
    p.L, p.R = mid - width / 1.2, mid + width / 1.2
    p.w, p.h = p.w / 0.72, p.h / 0.72
    draw(p)
    p.L, p.R, p.w, p.h, p.cap = keep
    for i in range(first, len(p.contours)):
        p.contours[i] = [(mid + (x - mid) * 0.6, raise_by + y * 0.6, on) for x, y, on in p.contours[i]]


for _ch, _digit, _lift in (("¹", _1, 0.42), ("²", _2, 0.42), ("³", _3, 0.42)):
    glyph(_ch, 30, 30, 400)(lambda p, d=_digit, k=_lift: small_figure(p, d, p.cap * k))


@glyph("⁄", 0, 0, 180)
def _fraction_slash(p):
    p.diag(p.L, 0, p.R, p.cap, p.w * 0.72)


def fraction(p, top, bottom):
    keep = (p.L, p.R)
    span = p.R - p.L
    p.L, p.R = keep[0], keep[0] + span * 0.34
    small_figure(p, top, p.cap * 0.42)
    p.L, p.R = keep[1] - span * 0.38, keep[1]
    small_figure(p, bottom, 0)
    p.L, p.R = keep
    p.diag(p.L + span * 0.2, 0, p.R - span * 0.24, p.cap, p.w * 0.66)


glyph("½", 30, 30, 900)(lambda p: fraction(p, _1, _2))
glyph("¼", 30, 30, 900)(lambda p: fraction(p, _1, _4))
glyph("¾", 30, 30, 900)(lambda p: fraction(p, _3, _4))


@glyph("ª", 40, 40, 400)
def _feminine(p):
    small_figure(p, _a, p.cap * 0.45)


@glyph("º", 40, 40, 400)
def _masculine(p):
    small_figure(p, _o, p.cap * 0.45)


GLYPHS["′"] = GLYPHS["'"]
GLYPHS["″"] = GLYPHS['"']


# Box drawing and blocks, for terminals: cells that touch their neighbours.


def box_cell(p, code):
    """Draws U+2500..U+259F from the character's Unicode name."""
    name = unicodedata.name(chr(code))
    lo, hi = -300, 1050
    cx, cy = p.adv / 2, (lo + hi) / 2
    thin = max(p.w * 0.8, 40)
    if "BLOCK" in name or "SHADE" in name:
        height = hi - lo
        eighths = {"ONE EIGHTH": 1, "ONE QUARTER": 2, "THREE EIGHTHS": 3, "HALF": 4, "FIVE EIGHTHS": 5,
                   "THREE QUARTERS": 6, "SEVEN EIGHTHS": 7}
        if "SHADE" in name:
            step = {"LIGHT": 4, "MEDIUM": 2, "DARK": 1}[name.split()[0]]
            for row in range(8):
                for col in range(4):
                    if (row + col) % step == 0 or (step == 1 and (row + col) % 4):
                        x, y = p.adv / 4 * col, lo + height / 8 * row
                        p.rect(x, y, x + p.adv / 4 * 0.6, y + height / 8 * 0.6)
            return
        if name == "FULL BLOCK":
            p.rect(0, lo, p.adv, hi)
            return
        part = next((v / 8 for k, v in sorted(eighths.items(), key=lambda kv: -len(kv[0])) if k in name), 0.5)
        if name.startswith("UPPER"):
            p.rect(0, hi - height * part, p.adv, hi)
        elif name.startswith("LOWER"):
            p.rect(0, lo, p.adv, lo + height * part)
        elif name.startswith("LEFT"):
            p.rect(0, lo, p.adv * part, hi)
        elif name.startswith("RIGHT"):
            p.rect(p.adv * (1 - part), lo, p.adv, hi)
        return
    if "DIAGONAL" in name:
        if "UPPER RIGHT TO LOWER LEFT" in name or "CROSS" in name:
            p.line(0, lo, p.adv, hi, thin)
        if "UPPER LEFT TO LOWER RIGHT" in name or "CROSS" in name:
            p.line(0, hi, p.adv, lo, thin)
        return
    words = name.replace("BOX DRAWINGS ", "").split()
    arms = {}
    style = None
    pending = []
    for word in words:
        if word in ("LIGHT", "HEAVY", "DOUBLE", "SINGLE", "ARC"):
            if pending:
                for side in pending:
                    arms[side] = word
                pending = []
            else:
                style = word
        elif word in ("UP", "DOWN", "LEFT", "RIGHT", "VERTICAL", "HORIZONTAL"):
            sides = {"VERTICAL": ("UP", "DOWN"), "HORIZONTAL": ("LEFT", "RIGHT")}.get(word, (word,))
            for side in sides:
                arms[side] = style
            if style is None:
                pending.extend(sides)
        elif word == "AND":
            style = None
    weight = {"HEAVY": thin * 1.9}
    gap = thin * 1.1
    dashes = 3 if "TRIPLE" in name else 4 if "QUADRUPLE" in name else 2 if "DOUBLE DASH" in name else 0
    if "ARC" in name:
        r = p.adv / 2
        sx = 1 if "RIGHT" in arms else -1
        sy = 1 if "UP" in arms else -1
        keep, p.w, p.h = (p.w, p.h), thin, thin
        start = {(1, 1): 180, (-1, 1): 270, (-1, -1): 0, (1, -1): 90}[(sx, sy)]
        p.arc(cx + sx * r, cy + sy * r, r, r, start, start + 90)
        p.w, p.h = keep
        p.line(cx, cy + sy * r, cx, hi if sy > 0 else lo, thin)
        return
    for side, kind in arms.items():
        t = weight.get(kind, thin)
        offsets = (-gap, gap) if kind == "DOUBLE" else (0,)
        for off in offsets:
            reach = t / 2 if kind != "DOUBLE" else gap + thin / 2
            if side in ("LEFT", "RIGHT"):
                x0, x1 = (0, cx + reach) if side == "LEFT" else (cx - reach, p.adv)
                if dashes:
                    seg = (x1 - x0) / dashes
                    for i in range(dashes):
                        p.line(x0 + seg * i, cy + off, x0 + seg * (i + 0.6), cy + off, t)
                else:
                    p.line(x0, cy + off, x1, cy + off, t)
            else:
                y0, y1 = (cy - reach, hi) if side == "UP" else (lo, cy + reach)
                if dashes:
                    seg = (y1 - y0) / dashes
                    for i in range(dashes):
                        p.line(cx + off, y0 + seg * i, cx + off, y0 + seg * (i + 0.6), t)
                else:
                    p.line(cx + off, y0, cx + off, y1, t)


for _code in range(0x2500, 0x25A0):
    glyph(chr(_code), 0, 0, 600)(lambda p, c=_code: box_cell(p, c))


# Accented letters: a base glyph and a mark placed over or under it.


def mark(p, kind, x, top):
    """Draws a diacritic centred on `x`, above a letter that reaches `top` (below the baseline for tails)."""
    w = p.w * 0.82
    y0 = top + 62
    y1 = y0 + 128
    if kind == "́":
        p.poly([(x - w * 0.55, y0), (x + w * 0.55, y0), (x + 70 + w * 0.6, y1 + 14), (x + 70 - w * 0.55, y1 + 14)])
    elif kind == "̀":
        p.poly([(x - w * 0.55, y0), (x + w * 0.55, y0), (x - 70 + w * 0.55, y1 + 14), (x - 70 - w * 0.6, y1 + 14)])
    elif kind in ("̂", "̌"):
        a, b = (y0, y1) if kind == "̂" else (y1, y0)
        spread = 105 + p.w * 0.25
        p.line(x - spread, a, x + w * 0.2, b, w * 0.82)
        p.line(x + spread, a, x - w * 0.2, b, w * 0.82)
    elif kind == "̃":
        keep = p.w
        p.w, height = w, p.h
        p.h = w
        wave(p, x - 150, x + 150, (y0 + y1) / 2)
        p.w, p.h = keep, height
    elif kind == "̈":
        r = p.w * 0.56
        gap = 62 + p.w * 0.35
        p.dot(x - gap, y0 + r, r)
        p.dot(x + gap, y0 + r, r)
    elif kind == "̇":
        p.dot(x, y0 + p.w * 0.6, p.w * 0.62)
    elif kind == "̊":
        keep = (p.w, p.h)
        p.w, p.h = w * 0.72, w * 0.72
        p.ring(x - 82, y0 - 16, x + 82, y0 + 148)
        p.w, p.h = keep
    elif kind == "̆":
        keep = (p.w, p.h)
        p.w, p.h = w * 0.9, w * 0.82
        p.bow(x - 118, y0, x + 118, y0 + 246, 190, 350)
        p.w, p.h = keep
    elif kind == "̄":
        p.rect(x - 125, y0 + 22, x + 125, y0 + 22 + p.h * 0.9)
    elif kind == "̋":
        for off in (-62, 82):
            p.poly([(x + off - w * 0.5, y0), (x + off + w * 0.5, y0), (x + off + 62 + w * 0.5, y1 + 8),
                    (x + off + 62 - w * 0.5, y1 + 8)])
    elif kind == "̧":
        keep = (p.w, p.h)
        p.w, p.h = w * 0.8, w * 0.7
        p.stem(x, -58, 10)
        p.bow(x - 90, p.desc * 0.95 + 10, x + 72, -30, -130, 90)
        p.w, p.h = keep
    elif kind == "̦":
        tail(p, x, -110)
    elif kind == "̨":
        keep = (p.w, p.h)
        p.w, p.h = w * 0.82, w * 0.72
        p.bow(x - 40, p.desc * 0.9, x + 150, 30, 120, 320)
        p.w, p.h = keep


MARKS = "̧̨̦̀́̂̃̄̆̇̈̊̋̌"


def composed(ch):
    """The (base, mark) a letter is made of, when both are drawn here."""
    parts = unicodedata.normalize("NFD", ch)
    if len(parts) != 2 or parts[1] not in MARKS or parts[0] not in GLYPHS:
        return None
    base, accent = parts
    if accent not in "̧̨̦":
        base = {"i": "ı", "j": "ȷ"}.get(base, base)
    return base, accent


def draw_composed(p, base, accent):
    GLYPHS[base][0](p)
    tall = base.isupper() or base in "bdfhklt"
    top = p.cap if base.isupper() else p.asc if tall else p.x
    x = p.mid
    if accent == "̨" and base in "aAuUqn":
        x = p.R - 110
    if base in "Ll" and accent == "̌":
        tail(p, p.R - 10 if base == "l" else p.mid + 40, top - p.w)
        return
    if base in "dt" and accent == "̌":
        tail(p, p.R + 40, top - p.w)
        return
    if base == "g" and accent == "̧":
        tail(p, p.mid, p.x + 190)
        return
    mark(p, accent, x, top)
