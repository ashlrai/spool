#!/usr/bin/env python3
"""Cut Spool's letters from the shapes in its name.

Stems and round reels, as in the wordmark. Two o's in a row become the endless
thread, in its own two colors, so every "tool", "loop" and "pool" carries it.
Text keeps its capitals in the page and shows them as small letters, like the
name does. Figures all take the same room, so they stand in columns. Needs
fontTools and brotli for the font, and nothing for `site/letters.json`, the
same shapes for the pictures that the website draws.
"""
import base64
import json
import math
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT, APP = ROOT / "site/spool.woff2", ROOT / "desktop/src/fonts.css"
UNIT = 5  # The x-height is 104 in the drawing and 520 in the font.
TALL, LOW = 148, -50
FIGURE = 110  # The room that each figure takes.
# The thread in front and the one behind: on paper, at night and on dye.
COLORS = [("3f4bd1", "a2afff"), ("a2afff", "5a68dd"), ("ffffff", "8f9bff")]
SIGNS = {".": "period", ",": "comma", "'": "quoteright", "\u2019": "quoteright", "-": "hyphen", "\u2014": "emdash",
         "?": "question", ":": "colon", "%": "percent", "\u2026": "ellipsis", "<": "less", ">": "greater", " ": "space",
         **{str(i): f"figure{i}" for i in range(10)}}
ROUND = "a c d e g o o_o q"
KERN = """
          pos r @round -30; pos r [period comma] -70; pos [v y w] @round -22; pos @round [v y w] -14;
          pos [v y w] [period comma] -70; pos k @round -26; pos f @round -26; pos t @round -10;
          pos r t 12; pos r y 14; pos e v -12; pos e t -8; pos o_o t -8; pos quoteright s -20;"""


def sweep(x, y, r, a, b):
    """Curves along a circle from one angle to another."""
    steps = math.ceil(abs(b - a) / 90)
    turn = math.radians(b - a) / steps
    k, out = 4 / 3 * math.tan(turn / 4) * r, []
    for i in range(steps):
        p = math.radians(a) + i * turn
        q = p + turn
        out.append(((x + r * math.cos(p) - k * math.sin(p), y + r * math.sin(p) + k * math.cos(p)),
                    (x + r * math.cos(q) + k * math.sin(q), y + r * math.sin(q) - k * math.cos(q)),
                    (x + r * math.cos(q), y + r * math.sin(q))))
    return out


def dot(x, y, r, hole=False):
    curves = sweep(x, y, r, *((0, 360) if hole else (360, 0)))
    return [curves[-1][-1], *curves]


def ring(x=52, y=52, out=52, inner=26):
    return [dot(x, y, out), dot(x, y, inner, hole=True)]


def arc(x, y, a, b, out=52, inner=26):
    """Part of a ring, cut straight across the thread."""
    there, back = sweep(x, y, out, b, a), sweep(x, y, inner, a, b)
    start = (x + out * math.cos(math.radians(b)), y + out * math.sin(math.radians(b)))
    turn = (x + inner * math.cos(math.radians(a)), y + inner * math.sin(math.radians(a)))
    return [[start, *there, (turn,), *back]]


def poly(*points, r=3):
    """A straight shape with the soft corners of the stems."""
    area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(points, points[1:] + points[:1]))
    points = points[::-1] if area > 0 else points
    out = []
    for i, v in enumerate(points):
        p, q = points[i - 1], points[(i + 1) % len(points)]
        (ax, ay), (bx, by) = ((o[0] - v[0], o[1] - v[1]) for o in (p, q))
        cut = min(r, math.hypot(ax, ay) / 2, math.hypot(bx, by) / 2)
        if ax * by - ay * bx < 0 or not r:  # A corner that points inwards stays sharp.
            out.append((v,))
            continue
        a, b = ((v[0] + x / math.hypot(x, y) * cut, v[1] + y / math.hypot(x, y) * cut) for x, y in ((ax, ay), (bx, by)))
        out += [(a,), tuple((e[0] + (v[0] - e[0]) * 2 / 3, e[1] + (v[1] - e[1]) * 2 / 3) for e in (a, b)) + (b,)]
    return [[out[-1][-1], *out]]


def bar(x, low=0, high=104, wide=26):
    return poly((x, low), (x, high), (x + wide, high), (x + wide, low))


def flat(x, y, right, high=24):
    return bar(x, y, y + high, right - x)


def away(x, y, a, high, out=48, inner=22):
    """The thread leaves a reel at this angle, goes on straight, and is cut level at a height."""
    cos, sin = math.cos(math.radians(a)), math.sin(math.radians(a))
    on = math.copysign(4, (high - y) / cos)  # It starts a little earlier, so no soft corner shows on the reel.
    near = [(x + r * cos + sin * on, y + r * sin - cos * on) for r in (out, inner)]
    far = [(u - sin * (high - v) / cos, high) for u, v in near]
    return poly(near[0], *far, near[1])


def loop():
    """The two o's: one thread crossed round two reels, as draw.py draws it."""
    r, half = 39, 47
    lean = math.degrees(math.acos(r / half))
    reach = math.sqrt(half**2 - r**2)
    cos, sin = r / half, reach / half
    along, across = (sin, cos), (cos, -sin)

    def strip(way, side, a, b, slant=0):
        """A straight piece of thread. `slant` cuts its end along the other one."""
        (dx, dy), (nx, ny) = way, side
        at = lambda s, w: (99 + dx * s + nx * w, 52 + dy * s + ny * w)
        return poly(at(a, -13), at(a, 13), at(b - slant * 13, 13), at(b + slant * 13, -13), r=0)

    front = arc(52, 52, 90, 360 - lean) + strip(along, across, -reach, reach) + arc(146, 52, -90, 180 - lean)
    # The thread behind stops 4.5 short of the one in front.
    down, side = (sin, -cos), (cos, sin)
    turn = 2 * sin * cos
    stop, slant = 17.5 / turn, (cos**2 - sin**2) / turn
    behind = arc(52, 52, lean, 90) + strip(down, side, -reach, -stop, slant)
    behind += arc(146, 52, 180 + lean, 270) + strip(tuple(-v for v in down), tuple(-v for v in side), -reach, -stop, slant)
    return front, behind


def figures():
    """One height for all, from the same reels, stems and straight thread as the letters."""
    side = lambda x: poly((x, 47), (x, 101), (x + 26, 101), (x + 26, 47), r=0)
    six = ring(48, 48, 48, 22) + away(48, 48, 147.6, TALL)
    return [
        arc(48, 100, 0, 180, 48, 22) + arc(48, 48, 180, 360, 48, 22) + side(0) + side(70),
        poly((-1, 105.4), (43.8, TALL), (66, TALL), (66, 0), (40, 0), (40, 108.5), (17, 86.6)),
        arc(48, 100, -37, 172, 48, 22) + away(48, 100, -37, 0) + flat(0, 0, 94),
        arc(46, 46.5, -150, 90, 46.5, 20.5) + arc(46, 107.5, -90, 150, 40.5, 14.5) + flat(32, 67, 48, 26),
        bar(54, 0, TALL) + flat(0, 28, 98) + poly((0, 40), (0, 52), (51, TALL), (80, TALL), (23, 40)),
        flat(12, 124, 88) + bar(12, 69, TALL) + flat(12, 69, 48, 26) + arc(46, 47.5, -150, 90, 47.5, 21.5),
        six,
        poly((0, 124), (0, TALL), (94, TALL), (49, 0), (21.8, 0), (59.5, 124)),
        ring(46.5, 46.5, 46.5, 20.5) + ring(46.5, 107.5, 40.5, 14.5),
        ring(48, 100, 48, 22) + away(48, 100, -32.4, 0),
    ]


def letters():
    """Each letter with the space it wants on both sides: round, straight or open."""
    o, n, v, t = 5.5, 7.5, 1, 2.5
    arch = arc(48, 56, 0, 180, 48, 22)
    s = arc(31.5, 72.5, 22, 252, 31.5, 7.5) + arc(31.5, 31.5, -158, 72, 31.5, 7.5)
    # A little under both rounds, so no hairline shows between them.
    s += poly((28.2, 65.7), (42.2, 61.2), (34.8, 38.3), (20.8, 42.8), r=0)
    front, behind = loop()
    return {
        "a": (o, n, ring() + bar(78)),
        "b": (n, o, ring() + bar(0, 0, TALL)),
        "c": (o, t, arc(52, 52, 48, 312)),
        "d": (o, n, ring() + bar(78, 0, TALL)),
        "e": (o, t, arc(52, 52, 0, 310) + flat(20, 43, 103.2, 18)),
        "f": (t, 0, bar(16, 0, 112) + arc(53, 111, 90, 180, 37, 11) + flat(52, 122, 64, 26) + flat(0, 80, 60)),
        "g": (o, n, ring() + bar(78, 1) + arc(52, 2, -148, 0)),
        "h": (n, n, bar(0, 0, TALL) + arch + bar(70, 0, 60)),
        "i": (n, n, bar(0) + [dot(13, 131.5, 16)]),
        "j": (0, n, bar(8, -14) + arc(-3, -13, -95, 0, 37, 11) + [dot(21, 131.5, 16)]),
        "k": (n, v, bar(0, 0, TALL) + poly((62, 104), (96, 104), (26, 20), (18, 20), (18, 51))
              + poly((68.6, 0), (101, 0), (57.9, 58.3), (38, 60), (28.2, 54.6))),
        "l": (n, n, bar(0, 0, TALL)),
        "m": (n, n, bar(0) + arc(42, 62, 0, 180, 42, 16) + bar(58, 0, 66) + arc(100, 62, 0, 180, 42, 16) + bar(116, 0, 66)),
        "n": (n, n, bar(0) + arch + bar(70, 0, 60)),
        "o": (o, o, ring()),
        "p": (n, o, ring() + bar(0, LOW)),
        "q": (o, n, ring() + bar(78, LOW)),
        "r": (n, 0, bar(0) + arc(50, 54, 90, 180, 50, 24) + flat(49, 78, 63, 26)),
        "s": (o, o, s),
        "t": (t, t, bar(17, 0, 136) + flat(0, 80, 60)),
        "u": (n, n, bar(70) + arc(48, 48, 180, 360, 48, 22) + bar(0, 44)),
        "v": (v, v, poly((0, 104), (28.5, 104), (50, 41.9), (71.5, 104), (100, 104), (64, 0), (36, 0))),
        "w": (v, v, poly((0, 104), (27.5, 104), (45, 40), (61, 104), (87, 104), (103, 40), (120.5, 104), (148, 104),
                         (117, 0), (90, 0), (74, 64), (58, 0), (31, 0))),
        "x": (v, v, poly((0, 104), (33, 104), (49.5, 76), (66, 104), (99, 104), (66.5, 53), (100, 0), (67, 0),
                         (49.5, 29), (32, 0), (-1, 0), (32.5, 53))),
        "y": (v, v, poly((0, 104), (28.5, 104), (50, 41.9), (71.5, 104), (100, 104), (46.7, LOW), (18.2, LOW), (35.5, 0))),
        "z": (t, t, poly((3, 104), (91, 104), (91, 83), (39, 24), (92, 24), (92, 0), (1, 0), (1, 21), (53, 80), (3, 80))),
        "period": (o, o, [dot(16, 16, 16)]),
        "comma": (o, o, [dot(16, 16, 16)] + poly((14, 14), (32, 16), (16, -26), (0, -26), r=2)),
        "quoteright": (o, o, [dot(16, 132, 16)] + poly((14, 130), (32, 132), (18, 96), (2, 96), r=2)),
        "hyphen": (n, n, flat(0, 41, 44, 22)),
        "emdash": (n, n, flat(0, 41, 88, 22)),
        "colon": (o, o, [dot(16, 16, 16), dot(16, 88, 16)]),
        "ellipsis": (o, o, [dot(16 + 42 * i, 16, 16) for i in range(3)]),
        "percent": (o, o, ring(30, 118, 30, 11) + ring(118, 30, 30, 11)
                    + poly((99, TALL), (123, TALL), (49, 0), (25, 0))),
        "less": (o, o, poly((82, 112), (82, 85), (34, 66), (82, 47), (82, 20), (0, 54), (0, 78))),
        "greater": (o, o, poly((0, 112), (0, 85), (48, 66), (0, 47), (0, 20), (82, 54), (82, 78))),
        "question": (o, o, arc(44, 104, -52, 172, 44, 18) + bar(31, 44, 74) + [dot(44, 16, 16)]),
        "space": (22, 22, []),
        ".notdef": (n, n, bar(0)),
        "o_o": (o, o, front + behind),
        "front": (o, o, front),
        "behind": (o, o, behind),
    }


def shapes():
    """The curves of each letter and the room it takes, in the units of the font."""
    drawn, out = letters(), {}
    for i, contours in enumerate(figures()):
        across = [p[0] for c in contours for p in [c[0], *(s[-1] for s in c[1:])]]
        drawn[f"figure{i}"] = ((FIGURE - min(across) - max(across)) / 2, 0, contours)
    for name, (left, right, contours) in drawn.items():
        ends = [p[0] for c in contours for p in [c[0], *(s[-1] for s in c[1:])]] or [0]
        at = lambda p: (round((p[0] + left) * UNIT), round(p[1] * UNIT))
        width = FIGURE if name.startswith("figure") else left + max(ends) + right
        out[name] = round(width * UNIT), [[at(start), *(tuple(map(at, part)) for part in parts)] for start, *parts in contours]
    return out


def sheet():
    """What the website needs to draw a line of text: for each letter its room and
    its outline as numbers, two for a line and six for a curve, and for each pair
    that wants it how much closer it stands."""
    drawn = shapes()
    name = {**{c: c for c in drawn if len(c) == 1}, **SIGNS, "oo": "front", "behind": "behind"}
    group = lambda text: (ROUND if text == "@round" else text.strip("[]")).split()
    sign = {n: c for c, n in name.items() if c != "'"} | {"o_o": "oo"}
    pairs = [(sign[a] + " " + sign[b], int(by)) for left, right, by in re.findall(r"pos (\[.*?\]|\S+) (\[.*?\]|\S+) (-?\d+);", KERN)
             for a in group(left) for b in group(right)]
    flat = lambda contour: [contour[0], *([n for p in part for n in p] for part in contour[1:])]
    letters = {c: [drawn[n][0], [flat(contour) for contour in drawn[n][1]]] for c, n in name.items()}
    return json.dumps({"letters": letters, "pairs": dict(pairs)}, separators=(",", ":")).replace('],"', '],\n"') + "\n"


def main():
    (ROOT / "site/letters.json").write_text(sheet())
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.cu2quPen import Cu2QuPen
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    drawn, glyphs, widths = shapes(), {}, {}
    for name, (width, contours) in drawn.items():
        pen = TTGlyphPen(None)
        curved = Cu2QuPen(pen, 0.6)
        for start, *parts in contours:
            curved.moveTo(start)
            for part in parts:
                (curved.curveTo if len(part) == 3 else curved.lineTo)(*part)
            curved.closePath()
        glyphs[name], widths[name] = pen.glyph(), width
    order = [".notdef", *(n for n in drawn if n != ".notdef")]
    both = {c: n for n in order if len(n) == 1 for c in (n, n.upper())}

    font = FontBuilder(1000, isTTF=True)
    font.setupGlyphOrder(order)
    font.setupCharacterMap({ord(c): n for c, n in {**both, **SIGNS}.items()})
    font.setupGlyf(glyphs)
    for name in order:
        glyph = font.font["glyf"][name]
        if glyph.numberOfContours > 0:
            glyph.flags[0] |= 0x40  # The shapes overlap, and are one letter.
    font.setupHorizontalMetrics({n: (widths[n], getattr(font.font["glyf"][n], "xMin", 0) or 0) for n in order})
    font.setupHorizontalHeader(ascent=TALL * UNIT, descent=LOW * UNIT)
    font.setupNameTable({"familyName": "Spool", "styleName": "Regular", "psName": "Spool", "version": "Version 1.0",
                         "copyright": "Ashlr, MIT license"})
    font.setupOS2(version=4, sTypoAscender=TALL * UNIT, sTypoDescender=LOW * UNIT, sTypoLineGap=0, usWinAscent=800,
                  usWinDescent=300, sxHeight=520, sCapHeight=520, usWeightClass=800, fsSelection=0x80)
    font.setupPost(keepGlyphNames=False)
    font.addOpenTypeFeatures(f"""
        feature liga {{ sub o o by o_o; }} liga;
        feature kern {{
          @round = [{ROUND}];{KERN}
        }} kern;
    """)
    font.setupCOLR({"o_o": [("front", 0), ("behind", 1)]}, version=0)
    font.setupCPAL([[tuple(int(c[i : i + 2], 16) / 255 for i in (0, 2, 4)) + (1,) for c in pair] for pair in COLORS])
    font.font.flavor = "woff2"
    font.save(OUT)
    print(OUT.relative_to(ROOT), OUT.stat().st_size, "bytes")
    data = base64.b64encode(OUT.read_bytes()).decode()
    APP.write_text(re.sub(r"(font-family:Spool;[^\n]*base64,)[^)]+", lambda m: m[1] + data, APP.read_text()))


if __name__ == "__main__":
    main()
