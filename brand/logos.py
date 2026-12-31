#!/usr/bin/env python3
"""Put the marks that the website shows into one picture, in the order of its list.

The marks and their notices are the app's own, in desktop/public/brands.
"""
import re
from html import escape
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


def readme():
    """A single sheet of linked labels. A mark stays with its name at any width."""
    labels = re.findall(r'src="site/images/tool-marks\.svg#([\w-]+)" alt="([^"]+)" width="(\d+)" height="34"',
                        (ROOT / "README.md").read_text())
    tiles = []
    for i, (name, label, width) in enumerate(labels):
        path = SITE / "images/workspaces/orca.svg" if name == "orca" else MARKS / f"{name}.svg"
        svg = re.search(r"<svg\b.*</svg>", path.read_text(), re.S)[0]
        head, body = svg.split(">", 1)
        head = re.sub(r'\s+(?:height|width)="[^"]+"', '', head)
        color = "#101828" if name == "orca" else "#f6f8fa"
        y = i * 34
        tiles.append(f'<view id="{name}" viewBox="0 {y} {width} 34"/>'
                     f'<g transform="translate(0 {y})">'
                     f'<rect class="card" x=".5" y=".5" width="{int(width) - 1}" height="33" rx="7"/>'
                     f'<rect x="5" y="5" width="24" height="24" rx="5" fill="{color}"/>'
                     f'{head} x="8" y="8" width="18" height="18">{body}'
                     f'<text x="35" y="22">{escape(label)}</text></g>')
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="256" height="' + str(len(labels) * 34) + '">\n'
            '<style>text{font:14px Arial,sans-serif;fill:#0969da}.card{fill:#fff;stroke:#d0d7de}'
            '@media(prefers-color-scheme:dark){text{fill:#79c0ff}.card{fill:#151b23;stroke:#3d444d}}</style>\n'
            + "\n".join(tiles) + "\n</svg>\n")


if __name__ == "__main__":
    (SITE / "logos.svg").write_text(picture())
    (ROOT / "site/images/tool-marks.svg").write_text(readme())
