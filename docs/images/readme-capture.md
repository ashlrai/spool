# README application captures

## Desktop Home and phone Usage

Both desktop Home images come from the UI built from
[source revision 983a5e0](https://github.com/ashlrai/spool/commit/983a5e088a3fe3e9493f7960301b20050129ebb1)
(package version 0.1.60) and rendered in Chromium.
The example in `desktop/tests/site-factory.ts` supplies 18
jobs across six tools and eight resource rings. The three dashed marks represent
local activity reports. They are separate from the job count.

To reproduce, build the desktop UI with its locked Vite version. Run the
Home portion of `desktop/tests/site-pictures.spec.ts` with `SPOOL_SITE_CAPTURE=1`
and an installed Chromium. It writes `loop.webp` and `loop-dark.webp` before
opening Live. Copy those files as `readme-pool.webp` and `readme-pool-dark.webp`.
Each is 840 × 604 pixels at 2× density.

The phone uses the [website’s example](../../brand/phone-preview.md).
Running its capture helper with the source revision above as the reference
reproduced both Usage files byte for byte. The phone shows a separate,
fictional set of plans. Both views used offline browser fixtures. No packaged
desktop app, real account, live factory or paired device was involved.

## Original animated tour

The original animation and its reduced-motion still show the tools, a historical
night of work and the loop.

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="story-still-dark.svg">
  <source media="(prefers-reduced-motion: reduce)" srcset="story-still.svg">
  <source media="(prefers-color-scheme: dark)" srcset="story-dark.svg">
  <img src="story.svg" alt="Every tool in one loop. Sixty-four tools start in a tangle, line up on a map around Spool, work through a historical night and end as beads on one endless loop.">
</picture>

## Earlier loop, Live and fleet map (v0.1.44)

The loop, Live, fleet and Changes captures use the actual desktop renderer at
[`e87ed621e24a2e2729f0724cb1bc44bebac14bd2`](https://github.com/ashlrai/spool/commit/e87ed621e24a2e2729f0724cb1bc44bebac14bd2).
The isolated example in `desktop/tests/site-factory.ts` supplies 18 jobs,
six grouped tool marks, three separate owner-local activity reports and eight
resource rings. The Live and fleet images are reused from `site/images/workshop`.
No live factory, account or provider was contacted.

The light and dark 840 × 604 GIFs each show one complete 4.32-second turn,
with 144 distinct frames (33⅓ fps), then settle. They sample every third
original frame, at approximately 62.5× actual animation speed. PNG stills
are the exact first frame. These are time-lapses of the synthetic example,
not production performance. The reduced-motion source remains static.

## Retained Home image and historical v0.1.35 captures

The retained Home and previous Live and fleet map WebP images were captured on December 28, 2026 from
exact source [`b4cf12e728ac06622a0da544afab69776740737b`](https://github.com/ashlrai/spool/commit/b4cf12e728ac06622a0da544afab69776740737b).
The built desktop UI was served from disk using the locked Vite build and the
synthetic IPC fixture in `desktop/tests/demo.ts`; no native packaged app,
production engine, provider, live accounts or user environment was read.
Home, Live and the map use the original example factory. The separate Home
loop clip uses a synthetic 30-job fixture, with five jobs per coding tool and
three owner-local reports (Dot, Duet and Instinct). The reports are not
independently observed jobs. The clip samples the actual UI animation's
performance clock at 15-second simulated intervals, and plays the 18 frames
at 240 ms per frame: it is a time-lapse, not actual operating speed.

Reproduce using installed, lock-matching dependencies, a known Chromium and
an isolated checkout (do not set `SPOOL_FACTORY` or `SPOOL`):

```sh
cd desktop
./node_modules/.bin/vite build
SPOOL_README_CAPTURE=1 SPOOL_TEST_CHROME=/path/to/chromium \
  ./node_modules/.bin/playwright test readme-pictures --workers=1
```

The opt-in capture creates WebP images at 2x density and PNG frame sequences
in Playwright's test output. Copy the WebP outputs without alteration; encode
each set of frames using ImageMagick
(`magick -delay 24 frame-*.png -colors 192 -layers Optimize -loop 1 loop.gif`).
The reduced-motion still is frame zero. The capture checks motion and the
actual displayed Codex and owner-local marks. Both tests passed using
the installed Chrome executable; both themes and the image outputs were
inspected. Synthetic fixture numbers are not performance claims.

## Historical v0.1.31 captures

The previous `readme-live.webp` and `readme-live-dark.webp` (available in Git history), and the retained `readme-loop.svg` and
`readme-loop-dark.svg`, were rendered on December 27, 2026 from exact Spool
source [`bcfaa8436dd27022ec2b68877d4e95028cc725a5`](https://github.com/ashlrai/spool/commit/bcfaa8436dd27022ec2b68877d4e95028cc725a5)
(v0.1.31). They show an example factory, not a customer's environment or
measured production activity. The app was built with its locked Vite version;
`desktop/tests/pictures.spec.ts` was run with the existing Chromium browser and
`SPOOL_FACTORY` and `SPOOL` unset, one worker. Both fixture tests passed. The
four assets are the unmodified outputs of that fixture, renamed for the README.
No live account, engine, private fleet, provider or capture of the user's
computer was involved. The example values are supplied by
`desktop/tests/demo.ts`.

## Generated example illustrations

The `readme-factory-loop*.svg` images are generated by
[`brand/readme_factory_loop.py`](../../brand/readme_factory_loop.py), using
the Home loop geometry and existing repository brand assets. Their 30 jobs,
three computers, and stacked agent counts are illustrative, not observations.
The two still variants provide the corresponding reduced-motion image.
The default teaser runs for 4.8 seconds and freezes; the continuous versions
are linked for readers who choose to watch them.
The previous unmodified application captures remain in this directory.


The `readme-fleet-branching*.svg` illustrations use selected synthetic values
from `desktop/tests/demo.ts` at source
[`37f9641`](https://github.com/ashlrai/spool/commit/37f9641c30129869de36521e7ce7222d22d85087).
They use the native map's compute → account/tool → model visual grammar,
with separate persistent agents and marked planned hosted continuity.
They are not native screenshots, and their figures do not describe the
same example as the loop illustration or live activity.
