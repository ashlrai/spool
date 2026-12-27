#!/usr/bin/env python3
"""Static and animated, illustrative README art from actual Spool brand assets.
No live data: the beads and counts below are deliberately synthetic. Geometry
is the Home loop in desktop/src/Loop.tsx (two reels at R=39, HALF=47).
"""
from math import acos, cos, dist, pi, sin, sqrt
from pathlib import Path
import sys
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parent.parent
BRANDS = ROOT / 'desktop/public/brands'
OUT = ROOT / 'docs/images'
NS = 'http://www.w3.org/2000/svg'
ET.register_namespace('', NS)
TOOLS = [('claude-code', 4), ('codex', 4), ('grok', 3), ('devin', 3), ('antigravity', 4),
         ('chatgpt-dot', 2), ('claude-duet', 2), ('instinct', 2), ('grokbot', 2), ('devin-bot', 2), ('muse', 2)]
R, HALF = 39, 47
LEAN = acos(R / HALF)
TURN, ACROSS = R * (1.5 * pi - LEAN), 2 * sqrt(HALF * HALF - R * R)
LONG = TURN + ACROSS + R * (pi / 2 - LEAN)
FRONT = 'M242 63A39 39 0 1 0 274.36 123.77L303.64 80.23A39 39 0 1 1 336 141'
BACK = 'M242 63A39 39 0 0 1 274.36 80.23L303.64 123.77A39 39 0 0 0 336 141'
SCALE, CX, CY = 2.95, 320, 270


def spot(share):
    half = (share % 1) * 2
    side, s = (1 if half % 2 < 1 else -1), half % 1 * LONG
    if s < TURN:
        x, y = side * (R * cos(pi / 2 + s / R) - HALF), -R * sin(pi / 2 + s / R)
    elif s < TURN + ACROSS:
        t = 1 - 2 * (s - TURN) / ACROSS
        x, y = side * t * (R * cos(LEAN) - HALF), t * R * sin(LEAN)
    else:
        a = pi + LEAN + (s - TURN - ACROSS) / R
        x, y = side * (R * cos(a) + HALF), R * sin(a)
    return f'{CX + SCALE*x:.2f} {CY + SCALE*y:.2f}'


def icon(name):
    """Embed authentic SVG, keeping its geometry, fill, masks and gradients.
    Only namespace private IDs, assign placement and remove root sizing."""
    tree = ET.parse(BRANDS / f'{name}.svg').getroot()
    for key in ('height', 'width', 'style'):
        tree.attrib.pop(key, None)
    tree.attrib.update(x='-14', y='-18', width='28', height='28', color='#171a3d')
    ids = {item.get('id'): f'{name}-{item.get("id")}' for item in tree.iter() if item.get('id')}
    for item in tree.iter():
        for key, value in item.attrib.items():
            if key == 'id':
                item.set(key, ids[value])
            else:
                for old, new in ids.items():
                    value = value.replace(f'url(#{old})', f'url(#{new})')
                    if value == '#' + old:
                        value = '#' + new
                item.set(key, value)
    return ET.tostring(tree, encoding='unicode')


def draw(dark, motion, teaser=False):
    paper, ink, quiet, edge = ('#17191e', '#f2f4fa', '#b4bbd2', '#3a3d51') if dark else ('#f8f9ff', '#171a3d', '#4e557b', '#d8dcf1')
    front, back = ('#7283ef', '#3b478c') if dark else ('#3f4bd1', '#a2afff')
    pills = []
    for i, (name, count) in enumerate(TOOLS):
        initial = spot(i / len(TOOLS))
        animation = ''
        if motion:
            # About a quarter of the normal circuit, then freeze. Keep the
            # same speed; default README motion never lasts beyond five seconds.
            trail = ';'.join(spot(i / len(TOOLS) + j / 192) for j in range(47 if teaser else 193))
            timing = 'dur="4.8s" fill="freeze"' if teaser else 'dur="20s" repeatCount="indefinite"'
            animation = f'<animateTransform attributeName="transform" type="translate" {timing} calcMode="linear" values="{trail}"/>'
        pills.append(f'<g id="bead-{name}" transform="translate({initial})">{animation}<title>{name}: {count} illustrative jobs</title><circle r="25" fill="#fff" stroke="{front}" stroke-width="2.5"/>{icon(name)}<rect x="-15" y="8" width="30" height="18" rx="9" fill="#171a3d"/><text y="22" text-anchor="middle" fill="#fff" font-size="16" font-weight="700">{count}</text></g>')
    # Odd seat count is deliberate, as in the real Home loop: crossing takes turns.
    return f'''<svg xmlns="{NS}" viewBox="0 0 640 500" width="640" height="500" role="img" aria-labelledby="title desc" font-family="system-ui,-apple-system,Segoe UI,sans-serif">
<title id="title">Spool, an illustrative software factory</title><desc id="desc">An example, not live data: 30 running jobs grouped under five coding-tool and six persistent-agent marks move along one Spool loop. Resources include subscriptions, hosted agents, local models and three example computers. Marks identify tools, not partnerships.</desc>
<rect x="1" y="1" width="638" height="498" rx="28" fill="{paper}" stroke="{edge}" stroke-width="2"/>
<text x="32" y="35" fill="{quiet}" font-size="17" font-weight="650" letter-spacing="1.5">ILLUSTRATIVE FACTORY · NOT LIVE</text>
<text x="32" y="88" fill="{ink}" font-size="40" font-weight="700">{sum(n for _,n in TOOLS)} jobs running</text>
<text x="34" y="113" fill="{quiet}" font-size="17">One loop, many agents. Each number is an example.</text>
<g transform="translate({CX} {CY}) scale({SCALE}) translate(-289 -102)"><mask id="cross" maskUnits="userSpaceOnUse" x="160" y="45" width="260" height="150"><rect x="160" y="45" width="260" height="150" fill="white"/><path d="{FRONT}" fill="none" stroke="black" stroke-width="31"/></mask><path d="{BACK}" fill="none" stroke="{back}" stroke-width="23" mask="url(#cross)"/><path d="{FRONT}" fill="none" stroke="{front}" stroke-width="23"/></g>
{''.join(pills)}
<path d="M32 425H608" stroke="{edge}" stroke-width="2"/>
<g fill="{ink}" font-size="22" font-weight="650"><text x="32" y="455">5 coding tools</text><text x="238" y="455">6 persistent</text><text x="447" y="455">3 computers</text></g>
<text x="32" y="481" fill="{quiet}" font-size="17">Subscriptions · hosted agents · local models</text>
</svg>\n'''


def check_geometry():
    assert sum(count for _, count in TOOLS) == 30
    for frame in range(193):
        points = [tuple(map(float, spot(i / len(TOOLS) + frame / 192).split())) for i in range(len(TOOLS))]
        assert all(26 < x < 614 and 120 + 26 < y < 425 - 26 for x, y in points)
        assert min(dist(a, b) for i, a in enumerate(points) for b in points[:i]) > 52


def main():
    check_geometry()
    for dark in (False, True):
        for mode in ('full', 'teaser', 'still'):
            name = 'readme-factory-loop' + ('' if mode == 'full' else '-'+mode) + ('-dark' if dark else '') + '.svg'
            path = OUT / name
            image = draw(dark, mode != 'still', mode == 'teaser')
            if '--check' in sys.argv:
                assert path.read_text() == image, name
            else:
                path.write_text(image)

if __name__ == '__main__':
    main()
