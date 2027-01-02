/* Draws the finished pictures that a phone shows where the script does not run: the hero loop, map and
   night, light and dark. It takes them from the page itself. Run it again when the tools
   or the night on the page change: node site/stills.mjs. It needs desktop/node_modules and cwebp. */
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const { webkit } = createRequire(new URL('../desktop/', import.meta.url))('@playwright/test')
const at = name => fileURLToPath(new URL(name, import.meta.url)), out = mkdtempSync(join(tmpdir(), 'spool-stills-'))
execFileSync('node', [at('build.mjs'), out])
const browser = await webkit.launch()
for (const colorScheme of ['light', 'dark']) {
  const page = await browser.newPage({ baseURL: 'https://spool.ashlr.ai', viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, colorScheme, reducedMotion: 'reduce' })
  await page.route('**', route => {
    const { pathname } = new URL(route.request().url())
    return route.fulfill({ path: join(out, pathname === '/' ? 'index.html' : pathname) })
  })
  await page.goto('/', { waitUntil: 'networkidle' })
  const hero = page.locator('.story > .step .hole canvas')
  await hero.waitFor({state:'visible'})
  await hero.screenshot({path:join(out,'hero.png')})
  execFileSync('cwebp', ['-quiet', '-q', '75', '-m', '6', join(out, 'hero.png'), '-o', at(`images/loop${colorScheme === 'dark' ? '-dark' : ''}.webp`)])
  for (const name of ['map', 'night']) {
    const picture = await page.evaluate(name => document.querySelector(`.${name} canvas`).toDataURL(), name)
    writeFileSync(join(out, 'still.png'), picture.split(',')[1], 'base64')
    execFileSync('cwebp', ['-quiet', '-q', '30', '-alpha_q', '30', '-m', '6', join(out, 'still.png'), '-o', at(`images/${name}${colorScheme === 'dark' ? '-dark' : ''}.webp`)])
  }
}
await browser.close()
rmSync(out, { recursive: true })
