# Public phone preview

Home, Inbox, Jobs, Usage and Leader show one fictional factory. Six agents from
four tools are working, three jobs are waiting and one sample export is ready
for review. The paired phone page comes from Spool commit
`b4591b337dbd4cebbf1cf5f04d5cc2644d610962`. The preview makes no release claim.

The capture helper supplies fixed data in place of the connection bootstrap in
memory. All requests, including the Usage and Leader examples, are local GETs.
It never starts a factory or pairs a device. It clicks the page's own tabs,
checks the artwork, counts and positions, and saves ten WebPs at quality 90.
Each is 390 × 844 CSS pixels at 2× resolution, in light or dark mode. The fixed
clock uses UTC. Font rendering can vary by browser and operating system.

## Capture

Use the pinned checkout for the first argument, with its locked desktop
Playwright dependencies installed. The helper also accepts a later checkout
when Git can verify the pinned renderer, markdown and brand files match.
Set `SPOOL_TEST_CHROME` to an installed Chromium binary if needed.

```sh
out=$(mktemp -d)
node brand/capture-phone-preview.mjs . "$out"
cp "$out"/phone*.webp site/images/
cp "$out"/phone-example.json site/
node site/build.mjs "$out/site"
node --test site/page.test.mjs
python3 -B -m unittest discover -s brand -p test_site.py
```

Only the pictures and `phone-example.json` go on the site. Keep the separate
`fixture.json` for local inspection. The JSON contains the app's loop, tab
icons and orbit keyframes. The site supplies local mark paths and the same
dark-mode filter used by the larger factory diagram.

The frame and common tab bar belong to the demo. Tap a tab, swipe across the
screen or use the arrow keys, Home or End. The Inbox reminders on Home and
Leader both open the example decision. Tap the loop to pause it. Motion stops
outside the viewport and while the document is hidden. Reduced motion uses
the still from the app. Without scripts the full Home picture includes its
own navigation. All factory actions are pictures.
