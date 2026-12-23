#!/usr/bin/env python3
"""Draw every Spool brand file from one idea: a thread crossed round two reels.

Standing up, the thread in front is an S. Lying down, it is the "oo" in the
name. Run this after a change, so no file is ever an older drawing.
Needs rsvg-convert for the app icon and the pictures in the menu bar.
"""
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess
import zlib

HERE = Path(__file__).resolve().parent
DESKTOP = HERE.parent / "desktop"
ICONS = DESKTOP / "src-tauri/icons"
DYE, INK, WASH, LIGHT, MID = "#3f4bd1", "#171a3d", "#a2afff", "#f2f4fa", "#5a68dd"
TILE = f'<path fill="{DYE}" d="M128 6C28 6 6 28 6 128s22 122 122 122 122-22 122-122S228 6 128 6Z"/>'


def n(value):
    return f"{value:.2f}".rstrip("0").rstrip(".") if abs(value) > 0.004 else "0"


class Loop:
    """Two reels of radius `r`, their centers `d` apart, and one crossed thread."""

    def __init__(self, x, y, r, d, end=0, lying=False):
        self.x, self.y, self.r, self.lying = x, y, r, lying
        slant = math.asin(2 * r / d)
        # Where the thread leaves the lower reel. The upper one mirrors it.
        self.off = d / 2 * math.cos(slant) * math.sin(slant), d / 2 * math.cos(slant) ** 2
        end = math.radians(end)
        self.reel = d / 2
        self.tip = r * math.cos(end), -d / 2 - r * math.sin(end)

    def at(self, x, y):
        x, y = (y, -x) if self.lying else (x, y)
        return f"{n(x + self.x)} {n(y + self.y)}"

    def edge(self, side, large, by=0, way=1):
        """From the tip round the upper reel, across, and round the lower one.

        `by` is how far beside the middle of the strand. It is outside on one reel and
        inside on the other. Half a turn of a strand is the same strand, so with `way`
        -1 this is the edge `by` beside the middle on the other side, coming back.
        """
        (ox, oy), (tx, ty), r = self.off, self.tip, self.r
        up, low, turn = r + by, r - by, 0 if side < 0 else 1

        def spot(x, y, reel, radius):
            return self.at(way * x * radius / r, way * (reel + (y - reel) * radius / r))

        return (f"{spot(tx, ty, -self.reel, up)}A{n(up)} {n(up)} 0 {large} {turn} {spot(side * ox, -oy, -self.reel, up)}"
                f"L{spot(-side * ox, oy, self.reel, low)}A{n(low)} {n(low)} 0 {large} {1 - turn} {spot(-tx, -ty, self.reel, low)}")

    def strand(self, side, large):
        return "M" + self.edge(side, large)

    def wound(self, side, large, width, turns=1, gap=0):
        """Threads side by side, together as wide as one of `width`, as shapes and not as lines."""
        step = (width + gap) / turns
        middle = [(turn - (turns - 1) / 2) * step for turn in range(turns)]
        half = (step - gap) / 2
        return "".join(f"M{self.edge(side, large, by + half)}L{self.edge(side, large, half - by, -1)}Z" for by in middle)

    def draw(self, width, front, back, gap, name):
        # In one ink, a lighter tint still tells the two threads apart.
        tint = ' stroke-opacity=".42"' if front == back else ""
        over, under = self.strand(-1, 1), self.strand(1, 0)
        line = f'fill="none" stroke-width="{width}"'
        # The thread behind stops just short of the one in front.
        return (f'<mask id="{name}" maskUnits="userSpaceOnUse" x="0" y="0" width="999" height="999">'
                f'<path fill="#fff" d="M0 0h999v999H0Z"/>'
                f'<path d="{over}" stroke="#000" fill="none" stroke-width="{n(width + 2 * gap)}"/></mask>'
                f'<path d="{under}" stroke="{back}"{tint} {line} mask="url(#{name})"/>'
                f'<path d="{over}" stroke="{front}" {line}/>')


def mark(x, y, front, back, name="m"):
    return Loop(x, y, 36, 82).draw(32, front, back, 5, name)


def bar(color, x, y, height):
    return f'<rect x="{n(x)}" y="{y}" width="26" height="{height}" rx="3" fill="{color}"/>'


def word(ink, front, back):
    """The x-height is 104, from 50 to 154. Returns the drawing and its width."""
    s = Loop(31.5, 102, 19.5, 41, 22)
    out = f'<path d="{s.strand(-1, 1)}" stroke="{ink}" stroke-width="24" fill="none"/>'
    out += bar(ink, 75, 50, 154) + f'<circle cx="127" cy="102" r="39" fill="none" stroke="{ink}" stroke-width="26"/>'
    out += Loop(289, 102, 39, 94, lying=True).draw(26, front, back, 4.5, "o")
    return out + bar(ink, 401, 6, 148), 427


def head(w, h):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" fill="none" role="img" aria-label="Spool">'


def tile(x, y, size):
    """The shape macOS gives every icon, measured on what macOS 27 draws."""
    long, bend, arc, side, near, far, mid = (
        size * 0.2588 * part for part in (1.52866, 1.08849, 0.86841, 0.63149, 0.07491, 0.37282, 0.16906))
    corner = [(long, 0), (bend, 0), (arc, 0), (side, near), (far, mid), (mid, far), (near, side),
              (0, arc), (0, bend), (0, long)]
    line = ""
    for right, below, points in ((1, 0, corner), (1, 1, corner[::-1]), (0, 1, corner), (0, 0, corner[::-1])):
        spots = [f"{n(x + (size - px if right else px))} {n(y + (size - py if below else py))}" for px, py in points]
        line += f"L{spots[0]}" + "".join("C" + " ".join(spots[i:i + 3]) for i in (1, 4, 7))
    return f"M{line[1:]}Z"


# The app icon is the mark close up: four threads side by side, so many that the reels are full.
APP = Loop(512, 512, 141, 320)
WIDTH, TURNS, GAP = 236, 4, 9
FRONT, UNDER, BACK = APP.wound(-1, 1, WIDTH, TURNS, GAP), APP.wound(-1, 1, WIDTH), APP.wound(1, 0, WIDTH, TURNS, GAP)
# Darker than in the mark, because at 16 pixels an S has to stand out from what is behind it.
BEHIND, BETWEEN = "#6f7cf0", "#5361da"


def layers():
    """The app icon for macOS 26 and later, which adds the light, the shadows and its own shape.

    `UNDER` keeps the thread behind from showing between the threads in front.
    """
    def color(value):
        parts = (int(value[i:i + 2], 16) / 255 for i in (1, 3, 5))
        return {"solid": "srgb:" + ",".join(f"{part:.5f}" for part in parts) + ",1.00000"}

    def fill(light, dark):
        return [{"value": color(light)}, {"appearance": "dark", "value": color(dark)}]

    def group(name, light, dark, shadow, glass=True):
        return {
            "layers": [{"name": name, "image-name": f"{name}.svg", "glass": glass,
                        "fill-specializations": fill(light, dark)}],
            "lighting": "individual", "specular": glass,
            "shadow": {"kind": "neutral", "opacity": shadow},
            "translucency": {"enabled": False, "value": 0.5}}

    icon = {
        "fill-specializations": fill(DYE, INK),
        "groups": [group("front", "#ffffff", LIGHT, 0.5), group("under", BETWEEN, INK, 0.6, glass=False),
                   group("back", BEHIND, MID, 0.3)],
        "supported-platforms": {"squares": ["macOS"]}}
    files = {f"Assets/{name}.svg": f'{head(1024, 1024)}<path fill="#fff" d="{shape}"/></svg>\n'
             for name, shape in {"front": FRONT, "under": UNDER, "back": BACK}.items()}
    return {ICONS / "Spool.icon" / name: text for name, text in
            {**files, "icon.json": json.dumps(icon, indent=2) + "\n"}.items()}


def app_icon(size, grid=False):
    """The app icon for everything else, with its depth drawn in.

    Older versions of macOS want clear space round the tile, for its shadow. At a few
    pixels the threads would only turn the S gray, so there it is one.
    """
    side = 824 if grid else 1000
    start, few = (1024 - side) / 2, size < 48
    front, back = (UNDER, APP.wound(1, 0, WIDTH)) if few else (FRONT, BACK)

    def shadow(name, down, blur, much):
        return (f'<filter id="{name}" x="-20%" y="-20%" width="140%" height="140%"><feDropShadow dx="0" dy="{down}" '
                f'stdDeviation="{blur}" flood-color="{INK}" flood-opacity="{much}"/></filter>')

    below = 'filter="url(#tile)" ' if grid else ""
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 1024 1024">'
            f'<defs>{shadow("tile", 10, 10, 0.35)}{shadow("front", 8, 12, 0.6)}</defs>'
            f'<path {below}fill="{DYE}" d="{tile(start, start, side)}"/>'
            f'<g transform="translate({n(start)} {n(start)}) scale({side / 1024:.4f})"><path fill="{BEHIND}" d="{back}"/>'
            f'<path fill="{BETWEEN}" filter="url(#front)" d="{UNDER}"/><path fill="#fff" d="{front}"/></g></svg>')


def menu_bar():
    """What the two pictures for the menu bar show: the mark lying down, at the size a menu bar shows on a sharp screen.

    The dot says without a color that something waits for a person. A Mac takes
    only the shape. Windows and Linux show this color, which is clear on a
    light and on a dark bar.
    """
    loop = Loop(22, 22, 8, 19.8, lying=True).draw(5.2, MID, MID, 1.7, "o")
    dot = f'<circle cx="39" cy="5" r="4.5" fill="{MID}"/>'
    return {ICONS / f"{name}.png": [head(44, 44) + loop + sign + "</svg>"]
            for name, sign in {"menu-bar": "", "menu-bar-waits": dot}.items()}


def texts():
    square = TILE + mark(128, 128, "#fff", "#8f9bff")
    files = {
        "spool-mark.svg": head(256, 256) + square + "</svg>\n",
        "spool-mark-mono.svg": head(104, 186) + mark(52, 93, INK, INK) + "</svg>\n",
    }
    colors = {"": (INK, DYE, WASH), "-dark": (LIGHT, WASH, MID), "-mono": (INK, INK, INK)}
    for name, inks in colors.items():
        letters, width = word(*inks)
        files[f"spool-wordmark{name}.svg"] = head(width, 204) + letters + "</svg>\n"
        if name != "-mono":
            files[f"spool-lockup{name}.svg"] = (
                head(312 + width, 256) + square + f'<g transform="translate(312 26)">{letters}</g></svg>\n')
    copies = {DESKTOP / copy: files["spool-mark.svg"] for copy in ("public/spool.svg", "public/brands/spool.svg")}
    return {**{HERE / name: text for name, text in files.items()}, **copies, **layers()}


# The kinds of picture in an .icns file, with the pixels of each.
ICNS = {"ic11": 32, "ic12": 64, "ic07": 128, "ic13": 256, "ic08": 256, "ic14": 512, "ic09": 512, "ic10": 1024}
ICO = (32, 16, 24, 48, 64, 128, 256)


def pictures():
    """Each file with the drawings of the pictures in it."""
    return {
        ICONS / "icon.icns": [app_icon(size, grid=True) for size in ICNS.values()],
        ICONS / "icon.ico": [app_icon(size) for size in ICO],
        **{ICONS / name: [app_icon(size)] for name, size in
           {"icon.png": 512, "128x128@2x.png": 256, "128x128.png": 128, "32x32.png": 32}.items()},
        HERE / "spool-app-icon.png": [app_icon(1024, grid=True)],
        **menu_bar()}


def seal(svg, png):
    """A mark for a picture that holds only while drawing and pixels stay together.

    Another version of rsvg-convert makes other pixels of the same drawing, so a check
    can't draw again and compare.
    """
    parts, at = [], 8
    while at < len(png):
        size, kind = struct.unpack(">I4s", png[at:at + 8])
        if kind == b"IDAT":
            parts.append(png[at + 8:at + 8 + size])
        at += size + 12
    return chunk(b"tEXtDrawing\0" + hashlib.sha256(svg.encode() + b"".join(parts)).hexdigest().encode())


def chunk(body):
    return struct.pack(">I", len(body) - 4) + body + struct.pack(">I", zlib.crc32(body))


def draw(svg):
    png = subprocess.run(["rsvg-convert"], input=svg.encode(), stdout=subprocess.PIPE, check=True).stdout
    return png[:-12] + seal(svg, png) + png[-12:]


def pack(kind, pngs):
    if kind == ".icns":
        body = b"".join(name.encode() + struct.pack(">I", len(png) + 8) + png for name, png in zip(ICNS, pngs))
        return b"icns" + struct.pack(">I", len(body) + 8) + body
    if kind == ".ico":
        out, at = struct.pack("<3H", 0, 1, len(pngs)), 6 + 16 * len(pngs)
        for size, png in zip(ICO, pngs):
            out += struct.pack("<4B2H2I", size % 256, size % 256, 0, 0, 1, 32, len(png), at)
            at += len(png)
        return out + b"".join(pngs)
    return pngs[0]


def stale():
    """The files that are not what this script draws."""
    start = b"\x89PNG\r\n\x1a\n"
    old = [path for path, text in texts().items() if not path.is_file() or path.read_text() != text]
    for path, drawings in pictures().items():
        found = path.read_bytes().split(start)[1:] if path.is_file() else []
        if len(found) != len(drawings) or any(
                seal(svg, start + png) not in png for svg, png in zip(drawings, found)):
            old.append(path)
    return old


def main():
    for path, text in texts().items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    for path, drawings in pictures().items():
        path.write_bytes(pack(path.suffix, [draw(svg) for svg in drawings]))


if __name__ == "__main__":
    main()
