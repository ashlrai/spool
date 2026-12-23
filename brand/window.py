#!/usr/bin/env python3
"""Draw the window that a Mac opens for the download, and arrange it.

The thread of the mark lies down and goes round the app and round the Applications
folder, so it shows the way that the app goes. The thread is made of characters. Run this
after a change. Needs rsvg-convert, and a Mac for its font Menlo.
"""
import itertools
import json
import math
import plistlib
import re
import struct

import draw
import type as letters

OUT = draw.DESKTOP / "src-tauri/dmg"
NAME, PICTURE = "Spool", ".background/window.png"
WIDTH, HEIGHT = 720, 480
APP, FOLDER, ICON, TEXT = (180, 180), (540, 180), 128, 13
TITLE = 32  # The bar of a window, which Finder counts in.
NIGHT = "#12142f"
# Finder writes the names in black or in white, as the person has set macOS. This is as far
# from the one as from the other.
LABEL = draw.MID

SIZE, ROW = 5, 5.2
CELL = SIZE * 1233 / 2048  # How wide Menlo draws each character.
REEL, WOUND, TURNS = 120, 78, 4
RAMP = "-~=+*xo#%@"


class Thread:
    """The middle of one strand of the loop: round a reel, across, and round the other."""

    def __init__(self, way):
        # `way` 1 is the thread in front. It comes from below the app and goes above the folder.
        half = (FOLDER[0] - APP[0]) / 2
        self.lean, self.way = math.asin(REEL / half), way
        self.round = math.pi / 2 + (math.pi / 2 - self.lean) + math.pi / 2
        self.across = 2 * math.sqrt(half ** 2 - REEL ** 2)

    def at(self, x, y):
        """How far along the thread and how far beside its middle a place is, or None."""
        y = (y - APP[1]) * self.way
        found = []
        turn = REEL * (math.pi + self.lean)
        for center, start, sign in ((APP[0], 0, 1), (FOLDER[0], turn + self.across, -1)):
            dx, dy = (x - center) * sign, y * sign
            # From the top of a reel, round its far side, to where the thread leaves it.
            angle = math.atan2(-dx, -dy) % math.tau
            if angle <= math.pi + self.lean:
                gone = angle * REEL
                found.append((start + (gone if sign > 0 else turn - gone), (math.hypot(dx, dy) - REEL) * sign))
        cos, sin = math.cos(self.lean), -math.sin(self.lean)
        dx, dy = x - (APP[0] + FOLDER[0]) / 2, y
        along, beside = dx * cos + dy * sin, -dx * sin + dy * cos
        if abs(along) <= self.across / 2:
            found.append((turn + self.across / 2 + along, beside))
        found = [(s, by) for s, by in found if abs(by) <= WOUND / 2]
        return min(found, key=lambda spot: abs(spot[1])) if found else None


THREADS = (Thread(1), draw.MID, "#ffffff"), (Thread(-1), "#232a78", "#6f7cf0")


def mix(a, b, share):
    return "#" + "".join(f"{round(int(a[i:i + 2], 16) * (1 - share) + int(b[i:i + 2], 16) * share):02x}" for i in (1, 3, 5))


def character(x, y):
    """What stands at a place of the picture, and its color."""
    for thread, dark, light in THREADS:
        spot = thread.at(x, y)
        if spot:
            break
    else:
        return " ", None
    along, beside = spot
    turn = (beside / WOUND + 0.5) * TURNS
    which = min(int(turn), TURNS - 1)
    # Each thread is round, and light runs along it toward the folder.
    bulge = math.sqrt(max(0, 1 - ((turn - which) * 2 - 1) ** 2))
    if bulge < 0.5:
        return " ", None
    run = ((along - which * 47) / 420) % 1
    glow = bulge ** 1.5 * (0.7 + 0.3 * run ** 2)
    return RAMP[min(int(glow * len(RAMP)), len(RAMP) - 1)], mix(dark, light, round(glow * 12) / 12)


def characters():
    lines = []
    for row in range(int(HEIGHT / ROW) + 1):
        y = (row + 0.5) * ROW
        cells = [character((column + 0.5) * CELL, y) for column in range(int(WIDTH / CELL) + 1)]
        if any(color for _, color in cells):
            runs = "".join(f'<tspan fill="{color or NIGHT}">{"".join(sign for sign, _ in group)}</tspan>'
                           for color, group in itertools.groupby(cells, key=lambda cell: cell[1]))
            lines.append(f'<text xml:space="preserve" x="0" y="{y + SIZE * 0.35:.1f}">{runs}</text>')
    return "".join(lines)


def headline(text, y, size):
    sheet = json.loads(letters.sheet())
    signs, at, last, out = re.findall("oo|.", text), 0, None, []
    for sign in signs:
        room, outline = sheet["letters"][sign]
        at += sheet["pairs"].get(f"{last} {sign}", 0)
        parts = [(outline, "#ffffff")]
        if sign == "oo":
            parts.append((sheet["letters"]["behind"][1], "#8f9bff"))
        for contours, color in parts:
            path = "".join("M{} {}".format(*first) + "".join(
                ("L" if len(part) == 2 else "C") + " ".join(map(str, part)) for part in rest) + "Z"
                for first, *rest in contours)
            out.append(f'<path fill="{color}" transform="translate({at} 0)" d="{path}"/>')
        at, last = at + room, sign
    scale = size / 1000
    return f'<g transform="translate({(WIDTH - at * scale) / 2:.2f} {y}) scale({scale} -{scale})">{"".join(out)}</g>'


def picture():
    labels = "".join(f'<rect x="{x - 52}" y="{y + ICON / 2 + 7}" width="104" height="22" rx="11" fill="{LABEL}"/>'
                     for x, y in (APP, FOLDER))
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH * 2}" height="{HEIGHT * 2}" viewBox="0 0 {WIDTH} {HEIGHT}">'
            f'<path fill="{NIGHT}" d="M0 0h{WIDTH}v{HEIGHT}H0Z"/>'
            f'<g font-family="Menlo" font-weight="bold" font-size="{SIZE}">{characters()}</g>{labels}'
            f'{headline("drag spool into applications", 392, 27)}'
            f'<text x="{WIDTH / 2}" y="424" text-anchor="middle" font-family="Menlo" font-size="11" fill="{draw.WASH}">'
            "If macOS stops Spool the first time: System Settings &#8594; Privacy &amp; Security &#8594; Open Anyway</text></svg>")


def alias():
    """How Finder finds the picture: by the name of the disk and the path on it.

    An alias also has room for the dates and numbers of one disk. They stay zero, and Finder
    goes by the path, so the same file fits every image.
    """
    folder, name = PICTURE.split("/")
    wide = lambda text: struct.pack(">H", len(text)) + text.encode("utf-16-be")
    body = struct.pack(">h28pI2shI64pII4s4shhI2s10s", 0, NAME.encode(), 0, b"H+", 5, 0, name.encode(), 0, 0,
                       b"", b"", -1, -1, 0, b"", b"")
    for tag, value in ((0, folder.encode()), (2, f"{NAME}:{folder}:{name}".encode()), (14, wide(name)), (15, wide(NAME)),
                       (18, f"/{PICTURE}".encode()), (19, f"/Volumes/{NAME}".encode())):
        body += struct.pack(">hH", tag, len(value)) + value + b"\0" * (len(value) % 2)
    body += struct.pack(">hH", -1, 0)
    return struct.pack(">4shh", b"", len(body) + 8, 2) + body


def arrangement():
    """The .DS_Store of the window. Finder keeps in this file how a folder looks.

    It is a small database: records in the order of their names in one block, a block that
    says where they are, and one that says which parts of the file are free.
    """
    def blob(value):
        return b"blob" + struct.pack(">I", len(value)) + value

    def plist(**value):
        return blob(plistlib.dumps(value, fmt=plistlib.FMT_BINARY))

    def place(x, y):
        return blob(struct.pack(">IIIHH", x, y, 0xFFFFFFFF, 0xFFFF, 0))

    window = plist(ContainerShowSidebar=False, ShowPathbar=False, ShowSidebar=False, ShowStatusBar=False,
                   ShowTabView=False, ShowToolbar=False, WindowBounds=f"{{{{240, 160}}, {{{WIDTH}, {HEIGHT + TITLE}}}}}")
    icons = plist(arrangeBy="none", backgroundColorBlue=1.0, backgroundColorGreen=1.0, backgroundColorRed=1.0,
                  backgroundImageAlias=alias(), backgroundType=2, gridOffsetX=0.0, gridOffsetY=0.0, gridSpacing=100.0,
                  iconSize=float(ICON), labelOnBottom=True, showIconPreview=False, showItemInfo=False,
                  textSize=float(TEXT), viewOptionsVersion=1)
    # Who has Finder show hidden files finds them below the picture.
    hidden = [(name, b"Iloc", place(120 + 160 * i, HEIGHT + 200))
              for i, name in enumerate((".background", ".DS_Store", ".fseventsd", ".VolumeIcon.icns"))]
    records = [(".", b"bwsp", window), (".", b"icvl", b"typeicnv"), (".", b"icvp", icons),
               (".", b"vSrn", b"long" + struct.pack(">I", 1)), *hidden,
               ("Applications", b"Iloc", place(*FOLDER)), (f"{NAME}.app", b"Iloc", place(*APP))]
    records.sort(key=lambda record: (record[0].lower(), record[1]))
    leaf = struct.pack(">II", 0, len(records)) + b"".join(
        struct.pack(">I", len(name)) + name.encode("utf-16-be") + key + value for name, key, value in records)

    # Each block as its place and the power of two that is its size.
    blocks = [(2048, 11), (32, 5), (4096, 12)]
    taken = [(0, 5), *blocks]

    def free(at, power):
        """The largest free blocks, found by halving."""
        inside = [(start, size) for start, size in taken if at <= start < at + 2 ** power]
        if not inside:
            return [(at, power)]
        return [] if (at, power) in inside else free(at, power - 1) + free(at + 2 ** (power - 1), power - 1)

    spare = free(0, 31)
    book = struct.pack(">II", len(blocks), 0) + b"".join(struct.pack(">I", at | power) for at, power in blocks)
    book = book.ljust(8 + 256 * 4, b"\0") + struct.pack(">IB4sI", 1, 4, b"DSDB", 1)
    for power in range(32):
        found = [at for at, size in spare if size == power]
        book += struct.pack(f">{1 + len(found)}I", len(found), *found)
    index = struct.pack(">5I", 2, 0, len(records), 1, 4096)
    file = bytearray(4 + 8192)
    file[0:36] = struct.pack(">I4sIII16x", 1, b"Bud1", 2048, 2048, 2048)
    for (at, power), body in zip(blocks, (book, index, leaf)):
        if len(body) > 2 ** power:
            raise ValueError("The arrangement does not fit its block.")
        file[4 + at:4 + at + len(body)] = body
    return bytes(file)


def sharp(png):
    """Say that the picture has two pixels for each point, or Finder shows it twice as large."""
    start = png.index(b"IDAT") - 4
    return png[:start] + draw.chunk(b"pHYs" + struct.pack(">IIB", 5669, 5669, 1)) + png[start:]


def stale():
    """The files that are not what this script makes."""
    png, file = OUT / "window.png", OUT / "DS_Store"
    return [path for path, same in ((png, lambda data: draw.seal(picture(), data) in data),
                                    (file, lambda data: data == arrangement()))
            if not path.is_file() or not same(path.read_bytes())]


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    (OUT / "window.png").write_bytes(sharp(draw.draw(picture())))
    (OUT / "DS_Store").write_bytes(arrangement())
