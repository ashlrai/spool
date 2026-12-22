#!/usr/bin/env python3
"""Draw every Spool brand file from one idea: a thread crossed round two reels.

Standing up, the thread in front is an S. Lying down, it is the "oo" in the
name. Run this after a change, so no file is ever an older drawing.
Needs rsvg-convert for the app icon and the pictures in the menu bar.
"""
import math
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent
DESKTOP = HERE.parent / "desktop"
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
        self.tip = r * math.cos(end), -d / 2 - r * math.sin(end)

    def at(self, x, y):
        x, y = (y, -x) if self.lying else (x, y)
        return f"{n(x + self.x)} {n(y + self.y)}"

    def strand(self, side, large):
        """From the tip round the upper reel, across, and round the lower one."""
        (ox, oy), (tx, ty), r = self.off, self.tip, n(self.r)
        turn = 0 if side < 0 else 1
        return (f"M{self.at(tx, ty)}A{r} {r} 0 {large} {turn} {self.at(side * ox, -oy)}"
                f"L{self.at(-side * ox, oy)}A{r} {r} 0 {large} {1 - turn} {self.at(-tx, -ty)}")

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


def png(path, svg):
    subprocess.run(["rsvg-convert", "-o", str(path)], input=svg.encode(), check=True)


def menu_bar():
    """The mark lying down, at the size a menu bar shows on a sharp screen.

    The dot says without a color that something waits for a person. A Mac takes
    only the shape. Windows and Linux show this color, which is clear on a
    light and on a dark bar.
    """
    loop = Loop(22, 22, 8, 19.8, lying=True).draw(5.2, MID, MID, 1.7, "o")
    dot = f'<circle cx="39" cy="5" r="4.5" fill="{MID}"/>'
    for name, sign in {"menu-bar": "", "menu-bar-waits": dot}.items():
        png(DESKTOP / f"src-tauri/icons/{name}.png", head(44, 44) + loop + sign + "</svg>")


def main():
    tile = TILE + mark(128, 128, "#fff", "#8f9bff")
    files = {
        "spool-mark.svg": head(256, 256) + tile + "</svg>\n",
        "spool-mark-mono.svg": head(104, 186) + mark(52, 93, INK, INK) + "</svg>\n",
    }
    colors = {"": (INK, DYE, WASH), "-dark": (LIGHT, WASH, MID), "-mono": (INK, INK, INK)}
    for name, inks in colors.items():
        letters, width = word(*inks)
        files[f"spool-wordmark{name}.svg"] = head(width, 204) + letters + "</svg>\n"
        if name != "-mono":
            files[f"spool-lockup{name}.svg"] = (
                head(312 + width, 256) + tile + f'<g transform="translate(312 26)">{letters}</g></svg>\n')
    for name, text in files.items():
        (HERE / name).write_text(text)
    for copy in ("public/spool.svg", "public/brands/spool.svg"):
        (DESKTOP / copy).write_text(files["spool-mark.svg"])
    # macOS icons sit on a grid, where the tile takes 824 of 1024.
    icon = (f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024">'
            f'<g transform="translate(79.7 79.7) scale(3.377)">{tile}</g></svg>')
    png(HERE / "spool-app-icon.png", icon)
    menu_bar()


if __name__ == "__main__":
    main()
