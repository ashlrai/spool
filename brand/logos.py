#!/usr/bin/env python3
"""Draw the website's sheet and the README's individual tool icons.

The marks and notices are in desktop/public/brands and site/images/workspaces.
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MARKS, SITE = ROOT / "desktop/public/brands", ROOT / "site"
CELL, ROW = 64, 8


def picture(compact=True):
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
        # Canonicalize decimal spelling without changing any path number.
        if compact:
            def decimal(match):
                sign, whole, fraction = match.groups()
                fraction = fraction.rstrip('0')
                return sign + ((whole or '0') if not fraction else ('' if whole == '0' else whole) + '.' + fraction)
            body = re.sub(r' d="[^"]+"', lambda path: re.sub(r'(?<![\d.])(-?)(\d*)\.(\d+)(?![\d.])', decimal, path[0]), body)
        rule = ' fill-rule="evenodd"' if "evenodd" in head else ""
        fill = re.search(r'fill="([^"]+)"', head)
        fill = f' fill="{fill[1]}"' if fill and fill[1] != "currentColor" else ""
        cells.append(f'<svg x="{i % ROW * CELL}" y="{i // ROW * CELL}" width="{CELL}" height="{CELL}" '
                     f'viewBox="{box}"{rule}{fill}>{body.replace("currentColor", "#000").strip()}</svg>')
    size = ROW * CELL, (len(names) + ROW - 1) // ROW * CELL
    return (f'<svg xmlns="http://www.w3.org/2000/svg"' + ('' if compact else ' xmlns:xlink="http://www.w3.org/1999/xlink"') + ' '
            f'width="{size[0]}" height="{size[1]}">{"".join(views)}{"".join(cells)}</svg>\n')


def readme(name):
    """GitHub may ignore an SVG fragment. Give each link a complete, self-contained image."""
    path = SITE / "images/workspaces/orca.svg" if name == "orca" else MARKS / f"{name}.svg"
    svg = re.search(r"<svg\b.*</svg>", path.read_text(), re.S)[0]
    head, body = svg.split(">", 1)
    head = re.sub(r'\s+(?:height|width)="[^"]+"', '', head)
    # The Stakpak artwork occupies only the middle half of its original canvas.
    if name == "stakpak":
        head = head.replace('viewBox="0 0 24 24"', 'viewBox="5 5 14 14"')
    background = "#101828" if name in ("orca", "junie") else "#f6f8fa"
    return ('<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48" color="#0d1117">\n'
            f'<rect x=".5" y=".5" width="47" height="47" rx="10" fill="{background}" stroke="#d1d9e0"/>\n'
            f'{head} x="6" y="6" width="36" height="36">{body}\n</svg>\n')


if __name__ == "__main__":
    (SITE / "logos.svg").write_text(picture())
    for name in re.findall(r'src="site/images/tool-([\w-]+)\.svg"', (ROOT / "README.md").read_text()):
        (SITE / f"images/tool-{name}.svg").write_text(readme(name))
