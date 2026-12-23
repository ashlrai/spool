#!/usr/bin/env python3
"""Put the marks that the website shows into one picture, in the order of its list.

The marks and their notices are the app's own, in desktop/public/brands.
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MARKS, SITE = ROOT / "desktop/public/brands", ROOT / "site"
CELL, ROW = 64, 8


def picture():
    names = re.findall(r'data-mark="([a-z0-9-]+)"', (SITE / "index.html").read_text())
    cells, views = [], []
    for i, name in enumerate(names):
        svg = (MARKS / f"{name}.svg").read_text()
        # A page can show one mark by its name, as /logos.svg#devin.
        views.append(f'<view id="{name}" viewBox="{i % ROW * CELL} {i // ROW * CELL} {CELL} {CELL}"/>')
        head, body = re.search(r"<svg([^>]*)>(.*)</svg>", svg, re.S).groups()
        box = re.search(r'viewBox="([^"]+)"', head)[1]
        # Two marks may use the same name for a gradient.
        body = re.sub(r"<title>.*?</title>", "", body)
        body = re.sub(r'\bid="([^"]+)"', rf'id="{i}-\1"', body)
        body = re.sub(r"url\(#([^)]+)\)", rf"url(#{i}-\1)", body)
        body = re.sub(r'href="#([^"]+)"', rf'href="#{i}-\1"', body)
        # A mark is small on a page. Nobody sees a third decimal, and all marks load on the first visit.
        body = re.sub(r' d="[^"]+"', lambda path: re.sub(
            r"\.\d{3,}", lambda part: f"{min(float(part[0]), .99):.2f}"[1:], path[0]), body)
        rule = ' fill-rule="evenodd"' if "evenodd" in head else ""
        fill = re.search(r'fill="([^"]+)"', head)
        fill = f' fill="{fill[1]}"' if fill and fill[1] != "currentColor" else ""
        cells.append(f'<svg x="{i % ROW * CELL}" y="{i // ROW * CELL}" width="{CELL}" height="{CELL}" '
                     f'viewBox="{box}"{rule}{fill}>{body.replace("currentColor", "#000").strip()}</svg>')
    size = ROW * CELL, (len(names) + ROW - 1) // ROW * CELL
    return (f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
            f'width="{size[0]}" height="{size[1]}">{"".join(views)}{"".join(cells)}</svg>\n')


if __name__ == "__main__":
    (SITE / "logos.svg").write_text(picture())
