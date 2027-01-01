# Spool brand

One thread, wound across two reels, with no beginning and no end.

That is what Spool does. Work goes out to every agent, results come back, and
each result starts the next job. It never runs out and it never sits still.

- **Standing up**, the thread in front draws an S. That is the mark.
- **Lying down**, the same thread is the "oo" in the name. The letters are one
  loop because the work is one loop.
- **The lighter part** is the same thread behind, on its way back. It is what
  is still coming. Never leave it out: without it there is only a letter.

| File | Use |
| --- | --- |
| `spool-mark.svg` | Avatars and favicons, at any size |
| `spool-app-icon.png`, `icon.*` and `Spool.icon` in `desktop/src-tauri/icons` | The app icon |
| `spool-wordmark.svg`, `spool-wordmark-dark.svg` | The name on light and dark |
| `spool-lockup.svg`, `spool-lockup-dark.svg` | Mark and name together |
| `spool-mark-mono.svg`, `spool-wordmark-mono.svg` | One-color print and engraving |
| `menu-bar.png`, `menu-bar-waits.png` in `desktop/src-tauri/icons` | The mark in the menu bar, with a dot when something waits for a person |

All of these come from `draw.py`. Change the drawing there and run it, never
one file by hand. `test_draw.py` fails when a file and the drawing differ. Leave clear space around the mark as wide as its thread.
Avoid outlines, shadows, gradients and tilting it.

## App icon

The app icon is the mark close up. Four threads lie side by side on two full reels, and
the thread in front throws a shadow on the one behind. Below 48 pixels it is one thread.

macOS 26 and later wants an icon in layers and adds the light, the shadows and the shape
itself. An icon that does not fill that shape gets a gray plate behind it. `Spool.icon` has
the layers, with colors for the dark look, and Tauri compiles it with Xcode 26. `icon.icns`
has the same shape drawn in, for older versions and for a build without Xcode 26. To see
the layers in every look, open `Spool.icon` in Icon Composer, which comes with Xcode.

| Script | What it makes |
| --- | --- |
| `draw.py` | The mark and the name |
| `window.py` | The window of the Mac download: its picture, and the `.DS_Store` that arranges it, in `desktop/src-tauri/dmg` |
| `type.py` | Spool's letters, for headings and for the picture beside a link to a page, which `site/card.mjs` draws. Two o's in a row become the thread |
| `logos.py` | The marks of other tools on the website, in one file |
| `film.mjs` | The [original animated tour](../docs/images/readme-capture.md#original-animated-tour) and its still |
| `desktop/tests/pictures.spec.ts` | The pictures of the app in `docs/images`, and the one for shared links. The loop, the spools and the fleet map show the factory that builds Spool, all others a made-up one |

Draw the last ones again when these views of the app change:

```sh
cd desktop && npx vite build && SPOOL_FACTORY=~/factory/pool.json npx playwright test pictures
```

It takes seconds, needs a `spool` that can read this factory, and changes nothing in it. Look
at the loop, the spools and the fleet map before you publish them, since they show real accounts,
computers and jobs. So no release does this by itself.

`test_site.py` checks that the website and the film show what is in this
repository and load nothing from anywhere else.

The thread may move, and only along itself, when agents are really working.
It stands still when nothing runs.

## Color

Indigo is a thread dye. The shades run from a light wash to a full dye.

| Name | Light | Dark | Use |
| --- | --- | --- | --- |
| Dye | `#3F4BD1` | `#A2AFFF` | The thread in front |
| Wash | `#A2AFFF` | `#5A68DD` | The thread behind |
| Ink | `#171A3D` | `#F2F4FA` | The name |
| Paper | `#FFFFFF` | `#17191E` | Surfaces |

The tile of the mark is `#3F4BD1` on light and on dark. The thread in front of it is
white and the one behind `#8F9BFF`. The app has accent colors to choose from, in
`desktop/src/accents.css`.

## In the app

| Where | What of the brand |
| --- | --- |
| The answer a page opens with, a page's name, a dialog's name, the welcome, big figures | Spool's letters, from 22 px. Below that they are hard to read |
| Everything else | Hanken Grotesk, which the app brings along |
| Home | The loop, with a mark for each job at work. It turns only while agents work |
| Beside the places at the left, below the tabs, and through the steps of a change | A thread that marks where you are |
| An allowance | A thread in the color of its provider |
| Buttons, links and what is chosen | The dye |

At night the loop and the line below the tabs are `#5A68DD`, so that the marks
on them are brighter than the thread. An account shows the mark of its tool, and a
model the mark of who makes it: Claude Code's figure for a Claude plan, Claude's
spark for Opus.

[`desktop/DESIGN.md`](../desktop/DESIGN.md) has the sizes, weights and distances,
and a test measures them on every page.

## Allowance spools

Each provider has a thread color in the app. The thickness of the thread is
the share of an allowance that is left. Always print the percentage beside
it. An empty allowance shows a bare core. A missing reading uses a dashed
core and is never drawn as zero. Provider logos belong to their owners.
