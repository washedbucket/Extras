"""Builds Cascade Sans, Cascade Mono, Cascade Grotesk and Cascade Neo Mono from the drawings in glyphs.py.

    python build.py <output directory>

`metrics.json` holds numbers measured from the faces the interfaces were laid out with (advance, ink box, stem), so
text keeps its place and size. No outline comes from another typeface. fontTools writes the files.
"""

import io
import json
import math
import os
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables.TupleVariation import TupleVariation
from fontTools.varLib.instancer import instantiateVariableFont

from glyphs import GLYPHS, Pen, composed, draw_composed

HERE = os.path.dirname(os.path.abspath(__file__))


def stems(points):
    """A stem thickness for any weight, straight between the given (weight, thickness) pairs."""

    def at(weight):
        for (w0, t0), (w1, t1) in zip(points, points[1:]):
            if weight <= w1:
                return t0 + (t1 - t0) * (weight - w0) / (w1 - w0)
        return points[-1][1]

    return at


# Heights and stem thicknesses are those of the faces the interfaces were laid out with.
FACES = {
    "sans": {"family": "Cascade Sans", "upm": 2048, "cap": 727, "x": 546, "asc": 757, "desc": -204,
             "ascender": 969, "descender": -241, "stem": stems([(100, 22.5), (400, 93), (900, 197)]),
             "axis": (100, 400, 900), "square": 1.0, "star": (270, 342, 54, 126, 198), "four_x": 0.3, "four_y": 0.28, "dollar_through": True,
             "a_bar": 0.28, "k_join": 0.34, "m_low": 0.0},
    "grotesk": {"family": "Cascade Grotesk", "upm": 1000, "cap": 700, "x": 488, "asc": 712, "desc": -200,
                "ascender": 984, "descender": -292, "stem": stems([(300, 64), (400, 84), (700, 132)]),
                "axis": (300, 400, 700), "square": 1.05, "square_dots": True, "spurs": True, "four_x": 0.3, "four_y": 0.24, "dollar_through": True,
                "t_top": 0.97, "bar_drop": -20, "e_bar": 0.55, "y_fork": 0.41, "k_join": 0.34, "m_low": 0.0, "u_y": True,
                "flat3": True, "star": (0, 45, 90, 135, 180, 225, 270, 315)},
    "mono": {"family": "Cascade Mono", "upm": 1000, "cap": 730, "x": 550, "asc": 730, "desc": -180,
             "ascender": 1020, "descender": -300, "stem": stems([(100, 50), (400, 90), (800, 150)]),
             "axis": (100, 400, 800), "square": 1.05, "mono": True, "square_dots": True, "flat3": True, "four_x": 0.12, "four_y": 0.28,
             "dollar_through": True, "bar_drop": 30, "y_fork": 0.38, "m_low": 0.38,
             "star": (0, 60, 120, 180, 240, 300)},
    "neomono": {"family": "Cascade Neo Mono", "upm": 1000, "cap": 710, "x": 530, "asc": 710, "desc": -150,
                "ascender": 1005, "descender": -295, "stem": stems([(100, 30), (400, 86), (900, 170)]),
                "axis": (100, 400, 900), "square": 1.02, "mono": True, "square_dots": True, "r_foot": True, "l_shift": 0.05, "four_x": 0.25,
                "four_y": 0.28, "dollar_through": True, "a_bar": 0.28, "a_bowl": 0.57, "y_fork": 0.41, "m_low": 0.14,
                "star": (90, 162, 234, 306, 18)},
}

# Apertures, stem places and hooks, fitted so each face sets like its reference.
TUNED = {
    "sans": {"C_open": 26, "c_open": 28, "s_end": 10, "s_top": 0.92, "f_stem": 0.42, "t_stem": 0.42, "W_mid": 1.0, "w_mid": 1.0, "two_ry": 0.25, "r_reach": 0.7},
    "mono": {"C_open": 30, "c_open": 28, "e_end": 312, "s_end": 10, "s_top": 0.88, "f_stem": 0.42, "f_hook": 0.4, "t_stem": 0.42, "t_hook": 0.4, "w_foot": 0.24, "W_mid": 1.0, "w_mid": 0.95, "seven_x": 0.4, "two_ry": 0.25, "r_drop": 0.24},
    "grotesk": {"C_open": 26, "c_open": 44, "s_end": 10, "f_stem": 0.48, "f_hook": 0.7, "t_stem": 0.42, "t_hook": 0.55, "w_foot": 0.21, "W_mid": 1.0, "w_mid": 1.0, "two_ry": 0.25, "r_drop": 0.36},
    "neomono": {"C_open": 26, "s_end": 10, "s_top": 0.92, "f_stem": 0.42, "f_hook": 0.4, "t_stem": 0.42, "t_hook": 0.55, "seven_x": 0.2, "two_ry": 0.25, "r_reach": 0.7},
}
for _name, _values in TUNED.items():
    FACES[_name].update(_values)

# Box drawing and blocks must reach the cell edges exactly, so they are never refitted.
CELLS = range(0x2500, 0x25A0)


def characters():
    """Everything the faces cover: the drawings, the spaces and every letter they compose."""
    chars = set(GLYPHS)
    for code in list(range(0x00C0, 0x0250)) + list(range(0x1E00, 0x1F00)):
        if composed(chr(code)):
            chars.add(chr(code))
    chars.update("      ​ ﻿")
    return sorted(chars)


SPACES = {" ": 281, " ": 281, " ": 500, " ": 1000, " ": 180, " ": 90, "​": 0,
          " ": 180, "﻿": 0}


def measured(name, ch, weight, metrics):
    """[advance, xMin, xMax, yMin, yMax] of the reference glyph at `weight`, or None."""
    known = sorted((int(w), v["glyphs"][str(ord(ch))]) for w, v in metrics.get(name, {}).items()
                   if str(ord(ch)) in v["glyphs"])
    if not known:
        return None
    value = known[0][1]
    for (w0, a0), (w1, a1) in zip(known, known[1:]):
        if weight >= w0:
            t = min(1.0, (weight - w0) / (w1 - w0))
            value = [a + (b - a) * t for a, b in zip(a0, a1)]
    return value


def advance(name, face, ch, weight, metrics):
    record = measured(name, ch, weight, metrics)
    if face.get("mono"):
        return 600
    if record:
        return record[0]
    if ch in SPACES:
        return SPACES[ch]
    pair = composed(ch)
    if pair:
        return advance(name, face, pair[0], weight, metrics)
    return GLYPHS[ch][2]


def replay(contour, pen):
    first = next(i for i, point in enumerate(contour) if point[2])
    points = contour[first:] + contour[:first]
    pen.moveTo(points[0][:2])
    pending = []
    for x, y, on in points[1:] + points[:1]:
        if not on:
            pending.append((x, y))
        elif pending:
            pen.qCurveTo(*pending, (x, y))
            pending = []
        else:
            pen.lineTo((x, y))
    pen.closePath()


def along(have0, have1, want0, want1):
    """Maps the drawn extent onto the measured one; a drawing too unlike it is only centred."""
    scale = (want1 - want0) / (have1 - have0) if have1 - have0 > 1 else 0
    if 0.6 <= scale <= 1.6:
        return lambda v: want0 + (v - have0) * scale
    shift = (want0 + want1 - have0 - have1) / 2
    return lambda v: v + shift


def fit(contours, record):
    pen = BoundsPen(None)
    for contour in contours:
        replay(contour, pen)
    if not pen.bounds:
        return contours
    x0, y0, x1, y1 = pen.bounds
    across, up = along(x0, x1, record[1], record[2]), along(y0, y1, record[3], record[4])
    return [[(across(x), up(y), on) for x, y, on in c] for c in contours]


def draw(name, face, ch, weight, metrics, slant):
    """The contours of one character in font units, and its advance."""
    width = advance(name, face, ch, weight, metrics)
    pair = None if ch in GLYPHS else composed(ch)
    base = pair[0] if pair else ch
    sides = GLYPHS[base][1] if base in GLYPHS else (0, 0)
    pen = Pen(face, weight, width, sides)
    record = None if ord(ch) in CELLS else measured(name, ch, weight, metrics)
    if record and record[2] > record[1]:
        pen.L, pen.R, pen.floor = record[1], record[2], record[3]
    else:
        record = None
    if pair:
        draw_composed(pen, *pair)
    elif ch in GLYPHS:
        GLYPHS[ch][0](pen)
    contours = fit(pen.contours, record) if record else pen.contours
    scale = face["upm"] / 1000
    contours = [[(round((x + y * slant) * scale), round(y * scale), on) for x, y, on in c] for c in contours]
    return contours, round(width * scale)


def to_glyph(contours):
    pen = TTGlyphPen(None)
    for contour in contours:
        replay(contour, pen)
    glyph = pen.glyph()
    # Strokes overlap by design; this flag makes rasterisers count each pixel once instead of darkening the joins.
    if glyph.numberOfContours > 0:
        glyph.flags[0] |= 0x40
    return glyph


def coordinates(contours):
    """The points in the order `to_glyph` stores them."""
    glyph = to_glyph(contours)
    if not contours:
        return []
    return list(glyph.coordinates)


def build(name, metrics, italic=False):
    face = FACES[name]
    low, default, high = face["axis"]
    slant = math.tan(math.radians(9.4)) if italic else 0
    chars = [c for c in characters() if ord(c) < 0x10000]
    names = [".notdef"] + [f"uni{ord(c):04X}" for c in chars]
    builder = FontBuilder(face["upm"], isTTF=True)
    builder.setupGlyphOrder(names)
    builder.setupCharacterMap({ord(c): f"uni{ord(c):04X}" for c in chars})
    scale = face["upm"] / 1000
    box = [[(round(60 * scale), 0, True), (round(60 * scale), round(700 * scale), True),
            (round(440 * scale), round(700 * scale), True), (round(440 * scale), 0, True)]]
    glyphs, widths, variations = {".notdef": to_glyph(box)}, {".notdef": (round(500 * scale), round(60 * scale))}, {}
    for ch, glyph_name in zip(chars, names[1:]):
        contours, width = draw(name, face, ch, default, metrics, slant)
        glyph = to_glyph(contours)
        glyphs[glyph_name] = glyph
        widths[glyph_name] = width
        base = coordinates(contours)
        entries = []
        for master, support in ((low, (-1.0, -1.0, 0.0)), (high, (0.0, 1.0, 1.0))):
            other, other_width = draw(name, face, ch, master, metrics, slant)
            moved = coordinates(other)
            assert len(moved) == len(base), f"{name} {ch!r}: the masters do not match"
            deltas = [(a[0] - b[0], a[1] - b[1]) for a, b in zip(moved, base)]
            # The four phantom points: origin, advance, and the vertical pair.
            deltas += [(0, 0), (other_width - width, 0), (0, 0), (0, 0)]
            entries.append(TupleVariation({"wght": support}, deltas))
        variations[glyph_name] = entries
    builder.setupGlyf(glyphs)
    table = builder.font["glyf"]
    metrics_table = {}
    for glyph_name in names:
        glyph = table[glyph_name]
        glyph.recalcBounds(table)
        width = widths[glyph_name]
        width = width[0] if isinstance(width, tuple) else width
        metrics_table[glyph_name] = (width, getattr(glyph, "xMin", 0))
    builder.setupHorizontalMetrics(metrics_table)
    ascender, descender = round(face["ascender"] * scale), round(face["descender"] * scale)
    builder.setupHorizontalHeader(ascent=ascender, descent=descender, lineGap=0)
    style = "Italic" if italic else "Regular"
    family = face["family"]
    builder.setupNameTable({"familyName": family, "styleName": style, "fullName": f"{family} {style}",
                            "psName": f"{family.replace(' ', '')}-{style}", "version": "Version 1.000",
                            "uniqueFontIdentifier": f"{family} {style} 1.000",
                            "copyright": "Copyright (c) washedbucket", "manufacturer": "washedbucket"})
    builder.setupOS2(version=4, sTypoAscender=ascender, sTypoDescender=descender, sTypoLineGap=0,
                     usWinAscent=ascender, usWinDescent=-descender, sxHeight=round(face["x"] * scale),
                     sCapHeight=round(face["cap"] * scale), usWeightClass=default, achVendID="CSCD",
                     fsSelection=(0x01 if italic else 0x40) | 0x80, fsType=0)
    builder.setupPost(isFixedPitch=1 if face.get("mono") else 0, italicAngle=-9.4 if italic else 0)
    builder.font["head"].macStyle = 2 if italic else 0
    builder.setupFvar([("wght", low, default, high, "Weight")], [])
    builder.setupGvar(variations)
    builder.setupMaxp()
    data = io.BytesIO()
    builder.save(data)
    return data.getvalue()


def static(data, weight, family=None):
    """One weight of a variable font, as a plain TrueType file."""
    font = instantiateVariableFont(TTFont(io.BytesIO(data)), {"wght": weight})
    font["OS/2"].usWeightClass = weight
    out = io.BytesIO()
    font.save(out)
    return out.getvalue()


def woff2(data):
    font = TTFont(io.BytesIO(data))
    font.flavor = "woff2"
    out = io.BytesIO()
    font.save(out)
    return out.getvalue()


FILE = {"neomono": "neo-mono"}


def main(out):
    with open(os.path.join(HERE, "metrics.json"), encoding="utf-8") as f:
        metrics = json.load(f)
    os.makedirs(out, exist_ok=True)

    def write(file, data):
        with open(os.path.join(out, file), "wb") as f:
            f.write(data)
        print(f"{file} {len(data) // 1024} KB")

    built = {name: build(name, metrics) for name in FACES}
    for name, data in built.items():
        write(f"cascade-{FILE.get(name, name)}.woff2", woff2(data))
    write("cascade-sans-italic.woff2", woff2(build("sans", metrics, italic=True)))
    for weight in (400, 450, 500, 550, 600, 650):
        write(f"cascade-sans-{weight}.ttf", static(built["sans"], weight))
    write("cascade-grotesk-500.ttf", static(built["grotesk"], 500))
    write("cascade-neo-mono-400.ttf", static(built["neomono"], 400))
    write("cascade-mono-400.ttf", static(built["mono"], 400))


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "out"))
