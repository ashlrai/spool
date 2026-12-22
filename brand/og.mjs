// The picture shown where somebody shares a link: the page's own loop beside
// its first line. Serve site/ first, then: node brand/og.mjs http://127.0.0.1:4173/
import { createRequire } from 'node:module'
const { chromium } = createRequire(new URL('../desktop/', import.meta.url))('@playwright/test')
const browser = await chromium.launch()
const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, colorScheme: 'light', reducedMotion: 'reduce' })
await page.goto(process.argv[2])
await page.evaluate(() => {
  document.documentElement.style.scrollBehavior = 'auto'
  document.querySelector('.top').remove()
  const last = [...document.querySelectorAll('.step')].at(-1)
  last.replaceChildren(document.querySelector('h1'))
  last.style.padding = 0
  last.firstChild.style.fontSize = '88px'
  scrollTo(0, last.offsetTop)
})
await page.waitForTimeout(800)
await page.screenshot({ path: new URL('../site/og.png', import.meta.url).pathname })
await browser.close()
