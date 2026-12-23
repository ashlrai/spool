// The website in a browser: each visitor gets the right file, and nothing is cut off.
// It needs desktop/node_modules. Run node --test site/page.test.mjs
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, afterEach, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const { expect, ...engines } = createRequire(new URL('../desktop/', import.meta.url))('@playwright/test')
const at = name => fileURLToPath(new URL(name, import.meta.url))
const out = mkdtempSync(join(tmpdir(), 'spool-site-'))
execFileSync('node', [at('build.mjs'), out])
const { apps } = JSON.parse(readFileSync(at('release.json')))
const policy = JSON.parse(readFileSync(at('vercel.json'))).headers[0].headers[0]
// Safari's engine on a Mac and Chrome's elsewhere, as in the tests of the app.
const chrome = process.env.SPOOL_TEST_CHROME
const browser = await engines[chrome || process.platform !== 'darwin' ? 'chromium' : 'webkit'].launch({ executablePath: chrome })
const wrong = []
afterEach(() => assert.deepEqual(wrong.splice(0), []))
after(async () => {
  await browser.close()
  rmSync(out, { recursive: true })
})

/** Open the first page from disk, with the server's security policy. */
async function visit(options, first = '') {
  const context = await browser.newContext({ baseURL: 'https://spool.ashlr.ai', ...options })
  await context.addInitScript(first)
  await context.route('**', route => {
    const { pathname } = new URL(route.request().url())
    const name = pathname === '/' ? 'index.html' : pathname.includes('.') ? pathname : `${pathname}.html`
    return route.fulfill({ path: join(out, name), headers: { [policy.key]: policy.value } })
  })
  const page = await context.newPage()
  page.on('pageerror', error => wrong.push(error.message))
  page.on('console', line => line.type() === 'error' && wrong.push(line.text()))
  await page.goto('/')
  return page
}

const says = architecture => `Object.defineProperty(navigator, 'userAgentData', {value:
  ${architecture && `{getHighEntropyValues: async () => ({architecture: '${architecture}'})}`}})`
for (const [who, userAgent, architecture, system, target] of [
  ['A Mac', 'Macintosh; Intel Mac OS X 10_15_7) Safari/605.1.15', undefined, 'macOS', 'aarch64-apple-darwin'],
  ['A Mac that says Intel', 'Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0.0.0', 'x86', 'macOS', 'x86_64-apple-darwin'],
  ['Windows', 'Windows NT 10.0; Win64; x64; rv:140.0) Firefox/140.0', undefined, 'Windows', 'x86_64-pc-windows-msvc'],
  ['Windows that says Arm', 'Windows NT 10.0; Win64; x64) Edg/140.0.0.0', 'arm', 'Windows', 'aarch64-pc-windows-msvc'],
  ['Ubuntu', 'X11; Ubuntu; Linux x86_64; rv:140.0) Firefox/140.0', undefined, 'Linux', 'x86_64-unknown-linux-gnu'],
]) test(`${who} gets its file with one click`, async () => {
  const page = await visit({ userAgent: `Mozilla/5.0 (${userAgent}` }, says(architecture))
  await expect(page.getByLabel(system)).toBeChecked()
  await expect(page.locator('#download')).toHaveText(`Download for ${system}`)
  await expect(page.locator('#download .mark')).toHaveCSS('mask-image', new RegExp(`/systems/${system.toLowerCase()}.svg`))
  // One button here too. The file for the other processor stays beside it.
  for (const button of ['#download', '.files .button:visible']) await expect(page.locator(button)).toHaveAttribute('href', apps[target].url)
  await expect(page.locator('.files a:visible')).toHaveCount(2)
})

test('A phone and a browser without scripts can choose every file', async () => {
  for (const options of [{ userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Safari/604.1' }, { javaScriptEnabled: false }]) {
    const page = await visit(options), found = []
    await expect(page.locator('#download')).toHaveAttribute('href', '#get')
    for (const [system, line] of [['Windows', /ps1 \| iex/], ['macOS', /sh \| sh/], ['Linux', /sh \| sh/]]) {
      await page.locator('.systems label', { hasText: system }).click()
      const links = page.locator('.files a:visible')
      await expect(links).toHaveText([new RegExp(`Download for ${system}`), new RegExp(`Download for ${system}`)])
      await expect(page.locator('.get [data-system].copy:visible code')).toHaveText(line)
      for (const link of await links.all()) found.push(await link.getAttribute('href'))
    }
    assert.deepEqual(found.sort(), Object.values(apps).map(app => app.url).sort())
  }
})

test('A phone hands the sentence for an agent to another app', async () => {
  const page = await visit({ hasTouch: true }, `Object.defineProperties(navigator, {
    share: {value: async ({ text }) => { window.shared = text }}, maxTouchPoints: {value: 5}})`)
  for (const box of await page.locator('.copy').filter({ has: page.getByRole('button', { name: 'Send' }) }).all()) {
    await box.getByRole('button', { name: 'Send' }).click()
    assert.equal(await page.evaluate(() => window.shared), await box.locator('code').textContent())
  }
  await expect(page.getByRole('button', { name: 'Send' })).toHaveCount(2)
})

test('One click copies a line, and the button says so', async () => {
  const page = await visit({}, `Object.defineProperty(navigator, 'clipboard', {value: {writeText: async text => { window.copied = text }}})`)
  for (const path of ['/', '/docs/start']) {
    await page.goto(path)
    for (const box of await page.locator('.copy:visible').all()) {
      await box.getByRole('button', { name: 'Copy' }).click()
      await expect(box.getByRole('button')).toHaveText('Copied')
      assert.equal(await page.evaluate(() => window.copied), await box.locator('code').textContent())
    }
  }
})

test('Every page fits into the window', async () => {
  const page = await visit()
  for (const name of readdirSync(out, { recursive: true }).filter(name => name.endsWith('.html'))) {
    await page.goto(`/${name}`)
    for (const width of [320, 390, 820, 1000, 1280, 1920]) {
      await page.setViewportSize({ width, height: 900 })
      const [wide, free] = await page.evaluate(() => {
        const [name, links] = ['.top .name', '.top nav'].map(part => document.querySelector(part)?.getBoundingClientRect())
        return [document.documentElement.scrollWidth, links ? links.left - name.right : 1]
      })
      assert.ok(wide <= width, `${name} at ${width} is ${wide} wide`)
      assert.ok(free > 0, `${name} at ${width}: the links run into the name`)
    }
  }
})
