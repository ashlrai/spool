// The website in a browser: each visitor gets the right file, and nothing is cut off.
// It needs desktop/node_modules. Run node --test site/page.test.mjs
// With SPOOL_PART=2/3 it runs the second of three shares, for computers that deal them out.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, describe, test as always } from 'node:test'
import { fileURLToPath } from 'node:url'
import { gzipSync } from 'node:zlib'
import { persistentReceipts } from './persistent-receipts.mjs'
import { starSnapshot } from './latest-numbers.mjs'
import { overnight } from './overnight.mjs'
import './pace.test.mjs'
import './stars.test.mjs'
import './contact.test.mjs'
import './auth.test.mjs'
import './cloud/schema.test.mjs'
import './api/cloud.test.mjs'
import './api/cloud/grants.test.mjs'

const [part, parts] = (process.env.SPOOL_PART ?? '1/1').split('/').map(Number)
assert.ok(part >= 1 && part <= parts, `SPOOL_PART is no share: ${process.env.SPOOL_PART}`)
let named = 0
const test = (...of) => { if (named++ % parts === part - 1) always(...of) }

const { expect, ...engines } = createRequire(new URL('../desktop/', import.meta.url))('@playwright/test')
const at = name => fileURLToPath(new URL(name, import.meta.url))
const out = mkdtempSync(join(tmpdir(), 'spool-site-'))
// Numbers as large as they may get, one moment for each week of two years.
const rows = Array.from({ length: 105 }, (_, week) => [new Date(Date.UTC(2026, 0, 5) + week * 7 * 864e5).toISOString(), week * 900, week * 850, week * 90])
const latest = Date.parse(rows.at(-1)[0]) / 1000
const pace = { bucket_seconds: 900, rows: [
  ...rows.slice(1, -1).map(([at]) => [Date.parse(at) / 1000, 900, 850]),
  [latest - 3600, 300, 283], [latest - 1800, 300, 284], [latest, 300, 283],
]}
writeFileSync(join(out, 'counted.json'), JSON.stringify({
  repository: 'ashlrai/spool', commit: 'c'.repeat(40), started_at: rows[0][0], read_at: rows.at(-1)[0], changes: 93600, verified: 88400, verified_since: rows[1][0],
  written_by_loop: 70000, last_7_days: { changes: 900, verified: 850 }, minutes_to_land: 38, releases: 120, stars: 9360, projects_with_topic: 3, people: ['somebody'], people_without_account: 0,
  agents: [{ id: 'claude', name: 'Claude Code', changes: 60000 }, { id: 'agy', name: 'Antigravity', changes: 30 }], lent: [], history: { step: 'week', rows }, pace,
}))
execFileSync('node', [at('build.mjs'), out, join(out, 'counted.json')])
// Every system has a text face of its own, and a wide one leaves less room. The
// tests bring one along, so that they find the same everywhere.
const text = readFileSync(at('../desktop/src/fonts.css'), 'utf8').match(/"Hanken Grotesk".*?base64,([^)]+)/)[1]
writeFileSync(join(out, 'text.woff2'), text, 'base64')
for (const name of readdirSync(out).filter(name => name.endsWith('.css'))) {
  const css = readFileSync(join(out, name), 'utf8').replaceAll('system-ui', 'Text')
  writeFileSync(join(out, name), `@font-face {font-family: Text; font-weight: 100 900; src: url(/text.woff2)}\n${css}`)
}
test('A star count needs a dated receipt for this repository', () => {
  const reading = { repository:'ashlrai/spool', stars:8, started_at:'2026-12-01T00:00:00Z', read_at:'2026-12-27T16:41:02Z' }
  assert.deepEqual(starSnapshot(reading), { count:8, observed_at:reading.read_at })
  assert.deepEqual(starSnapshot({ ...reading, stars:0 }), { count:0, observed_at:reading.read_at })
  const history = { kind:'observed_github_counts', count:8, observed_at:'2026-12-27T16:41:05Z' }
  assert.deepEqual(starSnapshot({ ...reading, star_history:history }), { count:8, observed_at:history.observed_at })
  assert.equal(starSnapshot({ ...reading, star_history:{ ...history, count:9 } }), null)
  assert.equal(starSnapshot({ ...reading, star_history:{ ...history, observed_at:'2026-12-27T16:40:02Z' } }), null)
  assert.equal(starSnapshot({ ...reading, star_history:{ ...history, observed_at:'2026-12-27T17:01:03Z' } }), null)
  for (const bad of [null, {}, { ...reading, repository:'other/spool' }, { ...reading, stars:-1 }, { ...reading, stars:'8' }, { ...reading, stars:1.5 }, { ...reading, stars:Infinity }, { ...reading, read_at:'2026-02-30T00:00:00Z' }, { ...reading, read_at:'<bad>' }]) {
    assert.equal(starSnapshot(bad), null)
  }
})

test('The persistent-agent guide supplies only exact contribution receipts', () => {
  const repo = 'https://github.com/ashlrai/spool'
  const header = '| Agent | What it needs once | A change of it that is part of Spool |\n| --- | --- | --- |\n'
  const rows = '| Alice | [incidental](' + repo + '/pull/2) | |\n| Bob | setup | [change](' + repo + '/pull/1) |\n'
  assert.deepEqual([...persistentReceipts(header + rows, ['Alice', 'Bob'], repo)], ['Bob'])
  for (const bad of [header.replace('Agent', 'Name') + rows, header + rows + rows, header + rows.replace('Alice', 'Other'), header + rows.replace(/\| Alice.*?\n/, ''), header + rows.replace('/pull/1', '/issues/1'), header + rows.replace('[change]', 'uncited [change]')]) {
    assert.throws(() => persistentReceipts(bad, ['Alice', 'Bob'], repo))
  }
})

const { apps } = JSON.parse(readFileSync(at('release.json')))
const siteConfig = JSON.parse(readFileSync(at('vercel.json')))
const policy = siteConfig.headers[0].headers[0]
const contactPolicy = siteConfig.headers.find(rule => rule.source === '/contact' && rule.missing).headers[0]
// Safari's engine on a Mac and Chrome's elsewhere, as in the tests of the app.
const chrome = process.env.SPOOL_TEST_CHROME
const browser = await engines[chrome || process.platform !== 'darwin' ? 'chromium' : 'webkit'].launch({ executablePath: chrome })
after(async () => {
  await browser.close()
  rmSync(out, { recursive: true })
})

/** Open the first page from disk, with the server's security policy. */
// The preview loads once the phone is scrolled to, and building it can move the screen
// out of view, where its entry turn never starts. So look again.
// What is above a part of the page can still grow and push it away again. So go there until `seen`
// is true, as somebody who reads would.
const arrive = (go, seen) => expect(async () => {
  await go()
  await seen(expect.configure({ timeout: 500 }))
}).toPass({ timeout: 10_000 })

async function showPhone(page) {
  const phone = page.locator('.phone-device')
  await arrive(() => phone.scrollIntoViewIfNeeded(), expect => expect(phone.locator('.phone-tabs')).toBeAttached())
  await phone.scrollIntoViewIfNeeded()
}

async function withPage({ missing, requests, canonicalContact, ...options }, fn, first = '') {
  const context = await browser.newContext({ baseURL: canonicalContact ? 'https://spoolsf.com' : 'https://spool.ashlr.ai', ...options })
  const wrong = []
  try {
    await context.addInitScript(first)
    await context.route('**', route => {
      const { pathname } = new URL(route.request().url())
      requests?.push(pathname)
      if (missing?.test(pathname)) return route.abort()
      const name = pathname === '/' ? 'index.html' : pathname.includes('.') ? pathname : `${pathname}.html`
      const selected = canonicalContact && pathname === '/contact' ? contactPolicy : policy
      return route.fulfill({ path: join(out, name), headers: { [selected.key]: selected.value } })
    })
    const page = await context.newPage()
    page.on('pageerror', error => wrong.push(error.message))
    page.on('console', line => line.type() === 'error' && wrong.push(line.text()))
    await page.goto(canonicalContact ? '/contact' : '/')
    await fn(page)
    assert.deepEqual(wrong.filter(text => !missing || !/load resource|loading/i.test(text)), [])
  } finally {
    await context.close()
  }
}

test('the canonical mobile hero refreshes GitHub stars without a newer work receipt',async()=>{
  const context=await browser.newContext({baseURL:'https://spoolsf.com',viewport:{width:390,height:844}})
  const observed=new Date((latest+60)*1000).toISOString()
  const homePolicy=JSON.parse(readFileSync(at('vercel.json'))).headers.find(row=>row.source==='/'&&row.missing?.length===2).headers[0]
  let calls=0
  try{
    await context.route('**',route=>{
      const {pathname}=new URL(route.request().url())
      if(pathname==='/api/latest-stars'){
        calls++
        return route.fulfill({json:{repository:'ashlrai/spool',count:9361,observed_at:observed}})
      }
      if(pathname==='/api/latest-numbers')return route.fulfill({status:503,json:{error:'No newer receipt'}})
      const name=pathname==='/'?'index.html':pathname.slice(1)
      return route.fulfill({path:join(out,name),headers:{[homePolicy.key]:homePolicy.value}})
    })
    const page=await context.newPage()
    await page.clock.install({time:new Date(observed)})
    await page.goto('/')
    await expect(page.locator('.star-cta')).toHaveAccessibleName('Star on GitHub 9,361 stars')
    await expect(page.locator('#star-date time')).toHaveAttribute('datetime',observed)
    assert.equal(calls,1)
    const box=await page.locator('.star-cta').boundingBox()
    assert.ok(box&&box.x>=0&&box.x+box.width<=390&&box.height>=44)
  }finally{await context.close()}
})

const says = architecture => `Object.defineProperty(navigator, 'userAgentData', {value:
  ${architecture && `{getHighEntropyValues: async () => ({architecture: '${architecture}', bitness: '64'})}`}})`

const wait = ms => new Promise(done => setTimeout(done, ms))
const phone = { viewport: { width: 390, height: 664 } }

/** Goes down the story like a thumb that rests now and then: which of its four pictures move while they are there. */
const moving = page => page.evaluate(async () => {
  const story = document.querySelector('.story'), moved = [false, false, false, false]
  const look = () => [...story.querySelectorAll('.hole canvas')].map(el => {
    const { top, bottom } = el.getBoundingClientRect()
    return bottom > 40 && top < innerHeight - 40 ? el.toDataURL() : undefined
  })
  const wait = ms => new Promise(done => setTimeout(done, ms))
  // Take three samples per picture, keeping all twelve stops on the drawings.
  for (const hole of story.querySelectorAll('.hole')) for (const at of [.75, .5, .25]) {
    const { top, height } = hole.getBoundingClientRect()
    scrollBy({ top: top + height / 2 - innerHeight * at, behavior: 'instant' })
    await wait(500)
    const before = look()
    await wait(300)
    look().forEach((picture, k) => { moved[k] ||= Boolean(before[k] && picture && picture !== before[k]) })
  }
  return moved
})

describe('site pages', { concurrency: 6 }, () => {
  for (const [width, colorScheme] of [[320, 'light'], [390, 'dark'], [1280, 'light']]) test(`The README story moves on load and respects reduced motion at ${width}px`, async () => {
    const intro = readFileSync(at('../README.md'), 'utf8').split('\n# Spool\n')[0]
    const picture = intro.slice(intro.lastIndexOf('<picture>')).trim()
    assert.ok(picture.endsWith('</picture>'), 'the embedded story needs no separate play link')
    const page = await browser.newPage({ viewport: { width, height: 844 }, isMobile: width < 600, hasTouch: width < 600, colorScheme, reducedMotion: 'no-preference' })
    try {
      // Use the README picture and the site's own files. Neither step fetches from a live server.
      await page.route('**/*', route => {
        const { origin, pathname } = new URL(route.request().url())
        if (origin !== 'https://spoolsf.com' || !/^\/docs\/images\/story(-still)?(-dark)?\.svg$/.test(pathname)) return route.abort()
        return route.fulfill({ path: join(out, pathname), headers: { [policy.key]: policy.value } })
      })
      await page.setContent(`<meta name="viewport" content="width=device-width"><base href="https://spoolsf.com/">${picture}`)
      const image = page.locator('picture img'), theme = colorScheme === 'dark' ? '-dark' : ''
      const selected = () => image.evaluate(img => img.complete && img.naturalWidth > 0 && new URL(img.currentSrc).pathname)
      const frame = async () => createHash('sha256').update(await page.screenshot()).digest('hex')
      const poster = `/docs/images/story-still${theme}.svg`
      await expect.poll(selected).toBe(`/docs/images/story${theme}.svg`)
      await expect.poll(frame).not.toBe(await frame())
      // A picture can be complete before it is painted with its own font. Take
      // the still when two looks at it agree.
      await page.emulateMedia({ reducedMotion: 'reduce' })
      await expect.poll(selected).toBe(poster)
      let still = await frame()
      await expect.poll(async () => {
        const before = still
        still = await frame()
        return still === before
      }, { intervals: [250] }).toBe(true)
      await page.emulateMedia({ reducedMotion: 'no-preference' })
      await expect.poll(selected).toBe(`/docs/images/story${theme}.svg`)
      await expect.poll(frame).not.toBe(await frame())
      await page.emulateMedia({ reducedMotion: 'reduce' })
      await expect.poll(selected).toBe(poster)
      await expect.poll(frame).toBe(still)
    } finally {
      await page.close()
    }
  })

  for (const [width, colorScheme] of [[250, 'light'], [320, 'dark'], [351, 'light'], [390, 'light'], [1280, 'dark']]) test(`The GitHub star link and dated count fit at ${width}px without scripts`, () => withPage({ viewport:{width,height:844}, colorScheme, javaScriptEnabled:false }, async page => {
    const star = page.locator('.star-cta')
    await expect(star).toHaveAttribute('href', 'https://github.com/ashlrai/spool')
    await expect(star).toHaveAccessibleName('Star on GitHub 9,360 stars')
    await expect(star).toHaveAccessibleDescription(/Counted .* UTC/)
    assert.equal(await page.locator('#star-date').evaluate(el => getComputedStyle(el).clipPath), 'inset(50%)')
    await expect(page.locator('#star-date time')).toHaveAttribute('datetime', rows.at(-1)[0])
    await star.scrollIntoViewIfNeeded()
    const box = await star.boundingBox()
    assert.ok(box && box.x >= 0 && box.x + box.width <= width && box.height >= 44)
    assert.ok(await page.locator('.star-callout').evaluate(el => el.scrollWidth <= el.clientWidth))
    // At 250px the existing community lists are wider than the screen; the CTA itself must fit.
    if (width >= 320) assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await star.focus()
    await expect(star).toBeFocused()
    const nav = page.locator('.top .star-nav')
    if (width > 300) {
      await expect(nav).toBeVisible()
      await expect(nav).toHaveAccessibleName('Star on GitHub')
      assert.ok(await page.evaluate(() => document.querySelector('.top .name').getBoundingClientRect().right < document.querySelector('.top nav').getBoundingClientRect().left))
    }
  }))

  test('A narrow header keeps Docs between Star and Download without scripts', () => withPage({
    viewport: { width: 351, height: 844 }, javaScriptEnabled: false,
  }, async page => {
    const nav = page.getByRole('navigation', { name: 'Main' })
    const docs = nav.getByRole('link', { name: 'Docs' })
    const download = nav.getByRole('link', { name: 'Download' })
    const tab = browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab'
    for (const width of [351, 350, 320]) {
      await page.setViewportSize({ width, height: 844 })
      await expect(docs).toBeVisible()
      await nav.getByRole('link', { name: 'Star on GitHub' }).focus()
      await page.keyboard.press(tab)
      await expect(docs).toBeFocused()
      await page.keyboard.press(tab)
      await expect(download).toBeFocused()
    }
    await docs.press('Enter')
    await expect(page).toHaveURL(/\/docs$/)
  }))

  for (const [who, userAgent, architecture, system, target, direct = Boolean(architecture)] of [
    ['A Mac', 'Macintosh; Intel Mac OS X 10_15_7) Safari/605.1.15', undefined, 'macOS', 'aarch64-apple-darwin'],
    ['A Mac that says Intel', 'Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0.0.0', 'x86', 'macOS', 'x86_64-apple-darwin'],
    ['A Mac that says Arm', 'Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0.0.0', 'arm', 'macOS', 'aarch64-apple-darwin'],
    ['Windows', 'Windows NT 10.0; Win64; x64; rv:140.0) Firefox/140.0', undefined, 'Windows', 'x86_64-pc-windows-msvc'],
    ['Windows that says Arm', 'Windows NT 10.0; Win64; x64) Edg/140.0.0.0', 'arm', 'Windows', 'aarch64-pc-windows-msvc'],
    ['Ubuntu', 'X11; Ubuntu; Linux x86_64; rv:140.0) Firefox/140.0', undefined, 'Linux', 'x86_64-unknown-linux-gnu'],
    ['Ubuntu that says Arm', 'X11; Ubuntu; Linux aarch64) Chrome/140.0.0.0', 'arm', 'Linux', 'aarch64-unknown-linux-gnu'],
    ['Debian', 'X11; Debian; Linux x86_64) Chrome/140.0.0.0', 'x86', 'Linux', 'x86_64-unknown-linux-gnu'],
    ['Fedora', 'X11; Fedora; Linux x86_64) Chrome/140.0.0.0', 'x86', 'Linux', 'x86_64-unknown-linux-gnu', false],
    ['Linux without a distribution name', 'X11; Linux aarch64) Chrome/140.0.0.0', 'arm', 'Linux', 'aarch64-unknown-linux-gnu', false],
  ]) test(`${who} gets ${direct ? 'its known file with one click' : 'both processor choices'}`, () => withPage({ userAgent: `Mozilla/5.0 (${userAgent}` }, async page => {
    await expect(page.getByLabel(system)).toBeChecked()
    const hero = page.locator('#download')
    if (direct) {
      await expect(hero).toHaveText(`Download for ${system}`)
      await expect(hero.locator('.mark')).toHaveCSS('mask-image', new RegExp(`/systems/${system.toLowerCase()}.svg`))
      await expect(hero).toHaveAttribute('href', apps[target].url)
    } else {
      await expect(hero).toHaveText('Choose installer')
      await expect(hero).toHaveAttribute('href', '#get')
    }
    // One button in the chooser. The file for the other processor stays beside it,
    // even when we cannot tell which it is.
    await expect(page.locator('.files .button:visible')).toHaveAttribute('href', apps[target].url)
    await expect(page.locator('.files a:visible')).toHaveCount(2)
  }, says(architecture)))

  const macUA = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Safari/605.1.15'
  for (const [caseName, hint] of [['rejected', 'async () => { throw Error("hint unavailable") }'], ['unknown', 'async () => ({architecture:"other",bitness:"64"})']])
    test(`${caseName === "unknown" ? "An" : "A"} ${caseName} processor hint leaves the chooser, not a guessed file`, () => withPage({ userAgent: macUA }, async page => {
      await expect(page.getByLabel('macOS')).toBeChecked()
      await expect(page.locator('#download')).toHaveText('Choose installer')
      await expect(page.locator('#download')).toHaveAttribute('href', '#get')
      await expect(page.locator('.files a:visible span')).toHaveText(['Apple silicon', 'Intel chips'])
    }, `Object.defineProperty(navigator,'userAgentData',{value:{getHighEntropyValues:${hint}}})`))

  const lateHint = `Object.defineProperty(navigator,'userAgentData',{value:{
    getHighEntropyValues: keys => new Promise(resolve => { window.processorKeys = keys; window.processorHint = resolve })
  }})`
  for (const [caseName, architecture, bitness] of [
    ['32-bit x86', 'x86', '32'], ['32-bit Arm', 'arm', '32'],
    ['empty', 'x86', ''], ['missing', 'x86', undefined], ['malformed', 'x86', 64],
  ])
    test(`A ${caseName} bitness hint keeps both installers and the chooser`, () => withPage({ userAgent: macUA }, async page => {
      await expect.poll(() => page.evaluate(() => typeof window.processorHint)).toBe('function')
      await page.evaluate(async reading => {
        window.processorHint(reading)
        await Promise.resolve()
      }, {architecture, bitness})
      await expect(page.getByLabel('macOS')).toBeChecked()
      await expect(page.locator('#download')).toHaveText('Choose installer')
      await expect(page.locator('#download')).toHaveAttribute('href', '#get')
      await expect(page.locator('.files a:visible span')).toHaveText(['Apple silicon', 'Intel chips'])
      assert.deepEqual(await page.evaluate(() => window.processorKeys), ['architecture', 'bitness'])
    }, lateHint))

  for (const changed of [false, true]) test(`A late processor hint ${changed ? 'does not undo another platform choice' : 'offers the known file only when ready'}`, () => withPage({
    viewport: { width: 393, height: 844 }, userAgent: macUA,
  }, async page => {
    const hero = page.locator('#download')
    await expect.poll(() => page.evaluate(() => typeof window.processorHint)).toBe('function')
    await expect(hero).toHaveText('Choose installer')
    await expect(hero).toHaveAttribute('href', '#get')
    await expect(page.locator('.files a:visible span')).toHaveText(['Apple silicon', 'Intel chips'])
    if (changed) {
      await page.locator('.systems label', { hasText: 'Windows' }).click()
      await expect(page.getByLabel('Windows')).toBeChecked()
    }
    await page.evaluate(() => window.processorHint({architecture:'x86', bitness:'64'}))
    if (changed) {
      await expect(hero).toHaveAttribute('href', '#get')
      await expect(page.getByLabel('Windows')).toBeChecked()
      await expect(page.locator('.files a:visible span')).toHaveText(['Intel and AMD', 'Arm'])
      await expect(page.locator('.files .button:visible')).toHaveAttribute('href', apps['x86_64-pc-windows-msvc'].url)
    } else {
      await expect(hero).toHaveText('Download for macOS')
      await expect(hero).toHaveAttribute('href', apps['x86_64-apple-darwin'].url)
      await expect(page.locator('.files .button:visible span')).toHaveText('Intel chips')
      await expect(page.locator('.files a:visible')).toHaveCount(2)
      await expect(page.locator('.files a:visible').first()).toHaveAttribute('data-chip', 'x86')
    }
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1))
  }, lateHint))

  for (const [chip, width] of [['arm', 1440], ['x86', 393]]) test(`A late processor hint keeps keyboard focus on ${chip} and both links in order`, () => withPage({
    viewport: { width, height: 844 }, userAgent: macUA, reducedMotion: 'reduce',
  }, async page => {
    const hero = page.locator('#download')
    await expect(hero).toHaveText('Choose installer')
    await hero.press('Enter')
    await expect(page).toHaveURL(/#get$/)
    const tab = browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab'
    await page.getByLabel('macOS').focus()
    await page.keyboard.press(tab)
    if (chip === 'x86') await page.keyboard.press(tab)
    const focused = page.locator(`.files [data-chip="${chip}"]:visible`)
    await expect(focused).toBeFocused()
    await page.evaluate(() => window.processorHint({architecture:'x86', bitness:'64'}))
    await expect(hero).toHaveAttribute('href', apps['x86_64-apple-darwin'].url)
    await expect(focused).toBeFocused()
    await expect(page.locator('.files .button:visible span')).toHaveText('Intel chips')
    await expect(page.locator('.files a:visible span')).toHaveText(['Apple silicon', 'Intel chips'])
  }, lateHint))

  test('A manual platform choice after detection returns the hero to the installer chooser', () => withPage({
    userAgent: macUA, viewport: { width: 393, height: 844 },
  }, async page => {
    const hero = page.locator('#download')
    await expect(hero).toHaveAttribute('href', apps['x86_64-apple-darwin'].url)
    const mac = page.getByLabel('macOS')
    await mac.focus()
    await page.keyboard.press('ArrowRight')
    await expect(page.getByLabel('Windows')).toBeChecked()
    await expect(hero).toHaveText('Choose installer')
    await expect(hero).toHaveAttribute('href', '#get')
    await expect(page.locator('.files a:visible')).toHaveCount(2)
    await expect(page.locator('.files .button:visible')).toHaveAttribute('href', apps['x86_64-pc-windows-msvc'].url)
    await hero.click()
    await expect(page).toHaveURL(/#get$/)
    await expect(page.getByLabel('Windows')).toBeChecked()
  }, says('x86')))

  test('A phone and a browser without scripts can choose every file', async () => {
    for (const options of [{ userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Safari/604.1' }, { javaScriptEnabled: false }]) {
      await withPage(options, async page => {
        const found = []
        await expect(page.locator('#download')).toHaveAttribute('href', '#get')
        for (const [system, line] of [['Windows', /ps1 \| iex/], ['macOS', /sh \| sh/], ['Linux', /sh \| sh/]]) {
          await page.locator('.systems label', { hasText: system }).click()
          const links = page.locator('.files a:visible')
          await expect(links).toHaveText([new RegExp(`Download for ${system}`), new RegExp(`Download for ${system}`)])
          await expect(page.locator('.get [data-system].copy:visible code')).toHaveText(line)
          for (const link of await links.all()) found.push(await link.getAttribute('href'))
        }
        assert.deepEqual(found.sort(), Object.values(apps).map(app => app.url).sort())
      })
    }
  })

  test('With reduced motion the installer highlight follows the keyboard choice immediately', () => withPage({
    viewport: { width: 320, height: 568 }, userAgent: macUA, reducedMotion: 'reduce',
  }, async page => {
    const systems = page.getByRole('group', { name: 'Your computer' })
    await systems.scrollIntoViewIfNeeded()
    await systems.getByRole('radio', { name: 'macOS' }).focus()
    // Measure at selection time, before a transition could finish.
    await systems.evaluate(el => el.addEventListener('change', () => {
      window.highlightGap = parseFloat(getComputedStyle(el, '::after').left) - el.querySelector(':checked + .bead').offsetLeft
    }, { once: true }))
    await page.keyboard.press('ArrowRight')
    const windows = systems.getByRole('radio', { name: 'Windows' })
    await expect(windows).toBeChecked()
    await expect(windows).toBeFocused()
    const gap = await page.evaluate(() => window.highlightGap)
    assert.ok(Math.abs(gap) < 1, `Highlight is ${gap}px from the selected system`)
  }))

  for (const width of [320, 1440]) test(`Both architecture choices are clear and keyboard reachable at ${width}px`, () => withPage({ viewport: { width, height: 900 }, javaScriptEnabled: false }, async page => {
    await page.locator('#get').scrollIntoViewIfNeeded()
    const mac = page.getByLabel('macOS')
    await mac.focus()
    await page.keyboard.press('ArrowRight')
    await expect(page.getByLabel('Windows')).toBeChecked()
    const links = page.locator('.files a:visible')
    await expect(links).toHaveCount(2)
    await expect(links.nth(0)).toContainText('Intel and AMD')
    await expect(links.nth(1)).toContainText('Arm')
    for (const link of await links.all()) {
      await expect(link.locator('b')).toBeVisible()
      const box = await link.boundingBox()
      assert.ok(box && box.width > 0 && box.height >= 44 && box.x >= 0 && box.x + box.width <= width + 1)
    }
    await links.nth(0).focus()
    // macOS WebKit requires Option-Tab to include links in keyboard navigation.
    await page.keyboard.press(browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab')
    await expect(links.nth(1)).toBeFocused()
    await expect(page.locator('.keys .key-boundary')).toHaveCount(0)
    await expect(page.locator('.keys figcaption')).toContainText('The agent can use the key’s authority during the run.')
    await expect(page.locator('.keys figcaption a[href="/docs/vault"]')).toHaveText('See vault limits')
  }))

  for (const [width, height] of [[320, 568], [375, 548], [390, 664], [430, 932], [844, 390], [820, 1180]]) {
    test(`On a screen of ${width} by ${height} each part has its whole picture beside or above its words`, () => withPage({ viewport: { width, height }, reducedMotion: 'reduce' }, async page => {
      await expect(page.locator('.hole.live')).toHaveCount(4)
      await expect(page.locator('#download')).toBeInViewport({ ratio: 1 }) // What to do first is there from the start.
      await page.waitForTimeout(700) // The marks come a few at a time.
      const parts = await page.evaluate(() => [...document.querySelectorAll('.step')].map(step => {
        const hole = step.querySelector('.hole'), el = hole.querySelector('canvas'), [box, ...others] = [hole, ...[...step.children].filter(child => child !== hole)].map(one => one.getBoundingClientRect())
        const dots = (x, y, w, h) => el.getContext('2d').getImageData(x, y, w, h).data.some(Boolean), { width: w, height: h } = el
        return {
          drawn: dots(0, 0, w, h), cut: dots(0, 0, w, 2) || dots(0, h - 2, w, 2) || dots(0, 0, 2, h) || dots(w - 2, 0, 2, h),
          inside: box.left >= 0 && box.right <= innerWidth && box.height <= innerHeight,
          clear: others.every(one => !one.height || one.bottom <= box.top || one.top >= box.bottom || one.right <= box.left),
        }
      }))
      assert.deepEqual(parts, Array(4).fill({ drawn: true, cut: false, inside: true, clear: true }))
    }))
  }

  for(const [width,height] of [[320,568],[375,548],[390,664],[430,932],[820,1180]]) test(`The ${width}px graph landing label stays inside with a wider system typeface`, () => withPage({ viewport:{width,height}, reducedMotion:'reduce' }, async page => {
    const canvas=page.locator('.hole.night canvas')
    await expect(canvas).toBeVisible()
    await expect.poll(()=>canvas.evaluate(el=>el.landingLabel?.right)).toBeGreaterThan(0)
    const result=await canvas.evaluate(el=>({right:el.landingLabel.right,width:el.width,cut:el.getContext('2d').getImageData(el.width-2,0,2,el.height).data.some(Boolean)}))
    assert.ok(result.right<=result.width-4,JSON.stringify(result))
    assert.equal(result.cut,false)
  }, `const original=CanvasRenderingContext2D.prototype.fillText;CanvasRenderingContext2D.prototype.fillText=function(text,x,y,...rest){
    if(text!=='Landed')return original.call(this,text,x,y,...rest)
    // Exercise a wider platform font in a real raster; the alignment must not rely on its width.
    this.save();this.font='600 14px monospace';
    const metrics=this.measureText(text);this.canvas.landingLabel={right:x+metrics.actualBoundingBoxRight};
    original.call(this,text,x,y,...rest);this.restore()
  }`))

  // Read the actual drawing, including the first frame painted before a canvas is attached.
  const providerFrames = `
    const proto = CanvasRenderingContext2D.prototype
    const {clearRect, drawImage, fillText} = proto
    proto.clearRect = function (...args) {
      this.canvas.frame = {number: (this.canvas.frame?.number ?? 0) + 1, tilted: 0, marks: 0, labels: 0}
      this.canvas.firstFrame ??= this.canvas.frame
      return clearRect.apply(this, args)
    }
    proto.drawImage = function (image, ...args) {
      if (this.canvas.frame && image instanceof HTMLCanvasElement && args.length === 8) {
        this.canvas.frame.marks++
        if (Math.abs(this.getTransform().b) > .1) this.canvas.frame.tilted++
      }
      return drawImage.call(this, image, ...args)
    }
    proto.fillText = function (text, ...args) {
      if (text === 'Agents') this.canvas.frame.labels = this.globalAlpha
      if (/ calls$/.test(text) || text === 'Local land') this.canvas.frame.graph = this.globalAlpha
      if (text === 'Models') this.canvas.frame.modelsEnd = args[0] + this.measureText(text).width
      if (text === 'Your computers') this.canvas.frame.computersStart = args[0]
      return fillText.call(this, text, ...args)
    }`

  const advance = (page, screens) => page.evaluate(n => scrollBy({ top: innerHeight * n, behavior: 'instant' }), screens)
  const loopDrawn = canvas => canvas.evaluate(({ frame }) => frame.marks > 20 && !frame.tilted && !frame.labels && !frame.graph)

  test('The desktop draws the map, the night and the loop before the plan chart', () => withPage({
    viewport: { width: 1440, height: 900 }, reducedMotion: 'no-preference',
  }, async page => {
    const canvas = page.locator('.stage canvas')
    const draws = () => canvas.evaluate(el => el.frame?.number)
    await expect.poll(draws).toBeGreaterThan(2)
    await expect(page.locator('.hole:visible')).toHaveCount(0)
    assert.ok(await canvas.evaluate(el => {
      const left = Math.ceil(document.querySelector('h1').getBoundingClientRect().right * el.width / innerWidth)
      return !el.getContext('2d').getImageData(0, 0, left, el.height).data.some(Boolean)
    }), 'the headline stays clear')
    assert.ok(await canvas.evaluate(el => el.frame.tilted > 20 && el.frame.labels === 0))
    const visit = selector => page.locator(selector).first().evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' }))
    await advance(page, .5)
    await expect.poll(() => canvas.evaluate(el => el.frame.labels > 0 && el.frame.labels < 1)).toBe(true)
    await visit('.words .step')
    await expect.poll(() => canvas.evaluate(el => el.frame.labels)).toBe(1)
    // Scroll by distance so that jumping to a heading cannot skip an intervening panel.
    await advance(page, .5)
    await expect.poll(() => canvas.evaluate(el => el.frame.labels > 0 && el.frame.graph > 0)).toBe(true)
    await advance(page, .5)
    await expect.poll(() => canvas.evaluate(el => el.frame.graph)).toBe(1)
    await expect(page.getByRole('heading', { name: 'A good night’s work' })).toBeInViewport({ ratio: 1 })
    await advance(page, .5)
    await expect.poll(() => canvas.evaluate(el => el.frame.graph > 0 && el.frame.marks > 10)).toBe(true)
    await advance(page, .5)
    await expect.poll(() => loopDrawn(canvas)).toBe(true)
    await expect(page.getByRole('heading', { name: 'Then round the loop again' })).toBeInViewport({ ratio: 1 })
    await visit('.spools')
    await expect(page.locator('.spools')).toBeInViewport()
    await expect(canvas).not.toBeInViewport()
    const covered = await draws()
    await page.waitForTimeout(200)
    assert.equal(await draws(), covered)
    await visit('.words .step')
    await expect.poll(draws).toBeGreaterThan(covered)
  }, providerFrames))

  for (const width of [390, 1440]) test(`Section headings enter once and respect motion changes at ${width}px`, () => withPage({
    viewport: { width, height: 844 }, reducedMotion: 'no-preference',
  }, async page => {
    const plans = page.locator('.pool h2').first()
    const visit = el => el.evaluate(node => node.scrollIntoView({ block: 'center', behavior: 'instant' }))
    const starts = () => page.evaluate(() => window.entered.filter(el => el.closest('.pool')).length)
    await expect(plans).toHaveCSS('opacity', '1')
    await visit(plans)
    await expect.poll(starts).toBe(1)
    await visit(page.locator('h1'))
    await expect(plans).not.toBeInViewport()
    await visit(plans)
    await expect(plans).toBeInViewport()
    await page.emulateMedia({ reducedMotion: 'reduce' })
    await expect(page.locator('html')).toHaveCSS('scroll-behavior', 'auto')
    await expect(plans).toHaveCSS('transform', 'none')
    const last = page.locator('.pool h2').last()
    // On a phone the story above is laid out anew a moment after that switch, and what is below it moves.
    await arrive(() => visit(last), expect => expect(last).toBeInViewport())
    await page.waitForTimeout(100)
    assert.equal(await starts(), 1)
  }, `window.entered = []
      const animate = Element.prototype.animate
      Element.prototype.animate = function (...args) {
        const motion = animate.apply(this, args)
        if (motion.id === 'section-in') window.entered.push(this)
        return motion
      }`))

  for (const width of [320, 390, 768, 1111, 1440]) test(`The workflow finishes before plans, proof and phone at ${width}px`, () => withPage({
    viewport: { width, height: 844 }, javaScriptEnabled: false,
  }, async page => {
    const order = await page.locator('main h1, main h2').allTextContents()
    assert.deepEqual(order.slice(0, 13).map(t => t.replace(/\s+/g, ' ')), [
      'Every tool in one loop', 'Room for all of them', 'A good night’s work', 'Then round the loop again',
      'Every plan in one pool', 'A good model for each job',
      '1,423 verified changes overnight', 'Check in from your phone', 'Look in whenever you like',
      'Get Spool', 'Use keys without holding them', 'The engineering flywheel', 'Find your tools',
    ])
    const sections = await page.locator('#story .step, .pool, #change, #app, #get, .keys, .flywheel, #tools').evaluateAll(nodes =>
      nodes.map(node => ({ name: node.id || node.classList[0], top: node.getBoundingClientRect().top, bottom: node.getBoundingClientRect().bottom })))
    assert.deepEqual(sections.map(s => s.name), ['step', 'step', 'step', 'step', 'pool', 'change', 'app', 'get', 'capabilities', 'flywheel', 'tools'])
    for (const [i, section] of sections.entries()) if (i) assert.ok(section.top >= sections[i - 1].bottom, section.name)
    const gaps = await page.evaluate(() => {
      const box = selector => document.querySelector(selector).getBoundingClientRect()
      return [box('.pool h2').top - box('#story').bottom,
        box('.spools + .beside').top - box('.spools').bottom,
        box('#change h2').top - box('#change').top,
        box('#tools h2').top - box('.flywheel').bottom]
    })
    for (const gap of gaps) assert.ok(gap >= 40 && gap <= 96, JSON.stringify(gaps))
    const phone = await page.locator('.phone').boundingBox()
    const chart = await page.locator('#change .beside').boundingBox()
    const examples = await page.locator('.turns').boundingBox()
    assert.ok(phone.y >= chart.y && examples.y >= phone.y)
    assert.ok(width > 900 ? phone.x >= chart.x + chart.width : phone.y >= chart.y + chart.height && examples.y >= phone.y + phone.height)
    const tab = browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab'
    const next = async locator => { await page.keyboard.press(tab); await expect(locator).toBeFocused() }
    await page.locator('.words summary').first().focus()
    await next(page.locator('details[aria-label="Spool graph"] summary'))
    await next(page.locator('.pool a[href="/docs/all-in#who-gets-the-next-job"]'))
    const rail = page.getByRole('group', { name: 'Example resource sidebar' })
    const rings = rail.locator('summary')
    await expect(rings).toHaveCount(8)
    for (const ring of await rings.all()) await next(ring)
    const plans = page.getByRole('region', { name: 'Plan allowances' })
    await next(plans)
    const before = await rail.boundingBox()
    const area = await plans.boundingBox()
    assert.ok(before.x >= 0 && before.x + before.width <= area.x && area.x + area.width <= width)
    const scrolls = await plans.evaluate(el => el.scrollWidth > el.clientWidth)
    assert.equal(await page.locator('.spools figcaption').isVisible(), scrolls)
    if (width === 320) assert.ok(scrolls)
    if (width === 1440) assert.ok(!scrolls)
    if (scrolls) {
      await page.keyboard.press('ArrowRight')
      await expect.poll(() => plans.evaluate(el => el.scrollLeft)).toBeGreaterThan(0)
      assert.equal((await rail.boundingBox()).x, before.x)
    }
    await next(page.locator('.pool a[href="/docs/queue#learn-from-results"]'))
    await page.locator('#fleet-map').focus()
    await next(page.locator('#change a[href="/docs/numbers#the-other-numbers"]'))
    await page.locator('#change summary').focus()
    for (const guide of ['inbox', 'phone']) await next(page.locator(`.phone a[href="/docs/${guide}"]`))
    await next(page.locator('.turns a').first())
    await page.locator('.keys a[href="/docs/vault"]').focus()
    for (const guide of ['chat#names-you-dictate', 'team#bring-in-what-you-know', 'outside'])
      await next(page.locator(`.keys a[href="/docs/${guide}"]`))
    await next(page.locator('.flywheel-repeat a'))
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
  }))

  for (const [width, colorScheme] of [[320, 'light'], [390, 'dark'], [1280, 'light']]) test(`The whole paired phone screen fits at ${width}px in ${colorScheme}`, () => withPage({ viewport: { width, height: 844 }, colorScheme, javaScriptEnabled: false }, async page => {
    const frame = page.locator('.phone-device'), image = frame.locator('img')
    await frame.scrollIntoViewIfNeeded()
    await expect.poll(() => image.evaluate(el => el.complete && el.naturalWidth)).toBe(780)
    assert.equal(await image.evaluate(el => el.naturalHeight), 1688)
    assert.equal(await image.evaluate(el => new URL(el.currentSrc).pathname), colorScheme === 'dark' ? '/images/phone-dark.webp' : '/images/phone.webp')
    const box = await image.evaluate(el => {
      const r = el.getBoundingClientRect(), picture = el.parentElement.getBoundingClientRect()
      return { left: r.left, right: r.right, width: r.width, height: r.height, clipped: r.height > picture.height + 1, viewport: innerWidth }
    })
    assert.ok(box.left >= 0 && box.right <= box.viewport && !box.clipped)
    assert.ok(Math.abs(box.height / box.width - 1688 / 780) < 0.02)
    assert.ok(await frame.evaluate(el => {
      const front = el.getBoundingClientRect(), stage = el.parentElement.getBoundingClientRect()
      return !matchMedia('(scripting: none)').matches || Math.abs(front.left + front.right - stage.left - stage.right) < 1
    }))
    await expect(page.locator('.phone')).toContainText('Its host must stay online and reachable.')
  }))

  for (const [width, colorScheme] of [[280, 'dark'], [320, 'light'], [390, 'dark'], [1280, 'light']]) test(`The iPhone preview switches five tabs at ${width}px in ${colorScheme}`, () => withPage({
    viewport: { width, height: 844 }, colorScheme, hasTouch: width < 900, isMobile: width < 900,
  }, async page => {
    const phone = page.locator('.phone-device'), image = phone.locator('img'), tabs = phone.getByRole('group', { name: 'Explore phone views' })
    await showPhone(page)
    await expect(tabs).toBeVisible()
    await expect(phone.locator('.phone-camera')).toBeVisible()
    await expect(page.locator('.phone-back')).toHaveAttribute('aria-hidden', 'true')
    assert.deepEqual(await tabs.locator('button span').allTextContents(), ['Home', 'Inbox', 'Jobs', 'Usage', 'Leader'])
    await expect(tabs.locator('button svg')).toHaveCount(5)
    await expect(phone).toHaveCSS('transform', 'none')
    const dock = () => tabs.evaluate(el => el.getBoundingClientRect().top - el.parentElement.getBoundingClientRect().top)
    const top = await dock()
    for (const name of ['Inbox', 'Jobs', 'Usage', 'Leader', 'Home']) {
      const button = tabs.getByRole('button', { name, exact: true })
      const box = await button.boundingBox()
      assert.ok(box.height >= 44 && box.width >= 44)
      assert.ok(await button.evaluate(el => el.scrollWidth <= el.clientWidth))
      if (name === 'Leader') { await button.focus(); await page.keyboard.press('Enter') }
      else if (width < 900) await button.tap()
      else await button.click()
      await expect(button).toHaveAttribute('aria-pressed', 'true')
      assert.equal(await tabs.locator('[aria-pressed="true"]').count(), 1)
      const file = '/images/phone' + (name === 'Home' ? '' : '-' + name.toLowerCase()) + (colorScheme === 'dark' ? '-dark' : '') + '.webp'
      await expect.poll(() => image.evaluate(el => el.complete && new URL(el.currentSrc).pathname)).toBe(file)
      assert.equal(await image.evaluate(el => el.naturalWidth), 780)
      assert.ok((await image.getAttribute('alt')).startsWith(name + ':'))
      assert.ok(Math.abs(top - await dock()) < 1)
    }
    assert.ok(await page.evaluate(() => {
      const rear = document.querySelector('.phone-back').getBoundingClientRect(), front = document.querySelector('.phone-device').getBoundingClientRect()
      return rear.left >= 0 && rear.left < front.left && front.right <= innerWidth && document.documentElement.scrollWidth <= innerWidth
    }))
  }))

  test('The iPhone illustration has five controls, a raised camera panel and no extra tab stops', () => withPage({
    viewport: { width: 390, height: 844 }, hasTouch: true, reducedMotion: 'reduce',
  }, async page => {
    const frame = page.locator('.phone-device'), rear = page.locator('.phone-back')
    await showPhone(page)
    await expect(frame.locator('.phone-controls')).toHaveAttribute('aria-hidden', 'true')
    await expect(rear.locator('.phone-lenses i')).toHaveCount(3)
    await expect(rear.locator('.phone-flash, .phone-mic, .phone-depth')).toHaveCount(3)
    await expect(page.locator('.phone-controls :is([tabindex], button, a)')).toHaveCount(0)
    await expect(frame.locator('.phone-motion')).toBeHidden()
    const controls = await frame.locator('.phone-controls').evaluate(group => {
      const frame = group.getBoundingClientRect()
      return [...group.children].map(button => {
        const box = button.getBoundingClientRect()
        return [button.className, box.left < frame.left ? 'left' : 'right', Math.round((box.top - frame.top) * 1000 / frame.height)]
      })
    })
    assert.deepEqual(controls, [
      ['phone-action', 'left', 185], ['volume-up', 'left', 260], ['volume-down', 'left', 350],
      ['phone-side', 'right', 285], ['phone-shutter', 'right', 610],
    ])
    assert.ok(await rear.evaluate(el => {
      const panel = el.querySelector('.phone-lenses')
      const [upper, lower, third] = panel.querySelectorAll('i')
      return panel.offsetWidth > .9 * el.offsetWidth && upper.offsetLeft === lower.offsetLeft &&
        third.offsetLeft > upper.offsetLeft && upper.offsetTop < third.offsetTop && third.offsetTop < lower.offsetTop
    }))
    assert.equal(await page.locator('.phone-stage').evaluate(el => el.getAnimations({ subtree: true }).length), 0)
  }))

  test('The iPhone turns once inside the narrow viewport and settles before the next visit', () => withPage({
    viewport: { width: 280, height: 670 }, hasTouch: true, isMobile: true,
  }, async page => {
    const frame = page.locator('.phone-device')
    await showPhone(page)
    await expect(page.locator('.phone-stage')).toHaveClass(/revealed/)
    await expect.poll(() => page.evaluate(() => window.turns)).toBe(1)
    await expect(frame).toHaveCSS('transform', 'none')
    assert.equal(await page.evaluate(() => window.extraWidth), 0)
    await page.evaluate(() => scrollTo({ top: 0, behavior: 'instant' }))
    await expect(frame).not.toBeInViewport()
    await arrive(() => frame.scrollIntoViewIfNeeded(), expect => expect(frame.locator('.phone-motion')).toHaveClass(/running/))
    await page.emulateMedia({ reducedMotion: 'reduce' })
    await expect(frame.locator('.phone-motion')).toBeHidden()
    await page.emulateMedia({ reducedMotion: 'no-preference' })
    await expect(frame.locator('.phone-motion')).toHaveClass(/running/)
    await expect(frame).toHaveCSS('animation-name', 'none')
    assert.equal(await page.evaluate(() => window.turns), 1)
  }, `window.turns = window.extraWidth = 0
      document.addEventListener('animationstart', event => {
        if (event.animationName !== 'phone-turn') return
        window.turns++
        function measure() {
          window.extraWidth = Math.max(window.extraWidth, document.documentElement.scrollWidth - innerWidth)
          if (getComputedStyle(event.target).transform !== 'none') requestAnimationFrame(measure)
        }
        measure()
      })`))

  test('The phone demo moves four counted groups only while visible, and can be paused', () => withPage({
    viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true,
  }, async page => {
    const frame = page.locator('.phone-device'), loop = frame.locator('.phone-motion'), groups = loop.locator('.home-bead')
    await showPhone(page)
    await expect(loop).toHaveAccessibleName('Pause example animation')
    await expect(loop).toBeVisible()
    assert.deepEqual(await groups.locator('text').allTextContents(), ['2', '2', '1', '1'])
    assert.deepEqual(await groups.locator('image').evaluateAll(nodes => nodes.map(el => el.getAttribute('href'))),
      ['codex', 'claude', 'gemini', 'devin'].map(id => '/marks/' + id + '.svg'))
    await expect(groups.first()).toHaveCSS('animation-duration', '18s')
    // The handset can enter view before its orbit starts. Sample the actual
    // visible, running orbit rather than an off-screen or paused animation.
    await arrive(() => loop.evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' })), async expect => {
      await expect(loop).toBeInViewport()
      await expect(groups.first()).toHaveCSS('animation-play-state', 'running')
    })
    const position = () => groups.first().evaluate(el => getComputedStyle(el).transform)
    const start = await position()
    await expect.poll(position).not.toBe(start)
    await loop.tap()
    await expect(loop).toHaveAccessibleName('Play example animation')
    await expect(groups.first()).toHaveCSS('animation-play-state', 'paused')
    // CSS reflects the requested pause before the compositor's pending pause
    // can settle on the next frame. Verify the animation's actual paused state.
    await groups.first().evaluate(async el => {
      const animations = el.getAnimations()
      await Promise.all(animations.map(animation => animation.ready))
      await new Promise(requestAnimationFrame)
      if (!animations.length || animations.some(animation => animation.pending || animation.playState !== 'paused')) throw new Error('Orbit did not settle paused')
    })
    const paused = await position()
    await page.waitForTimeout(120)
    assert.equal(await position(), paused)
    await loop.tap()
    await expect.poll(position).not.toBe(paused)
    await page.evaluate(() => scrollTo({ top: 0, behavior: 'instant' }))
    await expect(groups.first()).toHaveCSS('animation-play-state', 'paused')
    await arrive(() => frame.scrollIntoViewIfNeeded(), expect => expect(groups.first()).toHaveCSS('animation-play-state', 'running'))
    await page.emulateMedia({ reducedMotion: 'reduce' })
    await expect(loop).toBeHidden()
    await expect(page.locator('.phone-back')).toHaveCSS('animation-name', 'none')
  }))

  test('The phone demo opens the same inbox from Home and Leader and supports keyboard navigation', () => withPage({
    viewport: { width: 390, height: 844 }, reducedMotion: 'reduce', colorScheme: 'light',
  }, async page => {
    const frame = page.locator('.phone-device'), inbox = frame.getByRole('button', { name: 'Open the example inbox' })
    const active = name => expect(frame.locator('[aria-pressed=true]')).toHaveAccessibleName(name)
    await showPhone(page)
    await expect(frame.locator('.phone-motion')).toBeHidden()
    await inbox.click()
    await active('Inbox')
    await page.keyboard.press('End')
    await active('Leader')
    await inbox.click()
    await active('Inbox')
    await page.keyboard.press('ArrowRight')
    await active('Jobs')
    await page.emulateMedia({ colorScheme: 'dark' })
    await expect.poll(() => frame.locator('img').evaluate(el => el.complete && new URL(el.currentSrc).pathname)).toBe('/images/phone-jobs-dark.webp')
    await page.keyboard.press('Home')
    await active('Home')
    await page.keyboard.press('ArrowLeft')
    await active('Leader')
    assert.equal(await frame.evaluate(el => el.getAnimations({ subtree: true }).length), 0)
  }))

  test('The phone demo waits for the new theme when it changes during a tab switch', () => withPage({
    viewport: { width: 390, height: 844 }, reducedMotion: 'reduce', colorScheme: 'light',
  }, async page => {
    const frame = page.locator('.phone-device'), image = frame.locator('img')
    const tab = name => frame.getByRole('button', { name, exact: true })
    const shown = () => image.evaluate(el => el.complete && el.naturalWidth && new URL(el.currentSrc).pathname)
    let light, dark
    await page.route('**/images/phone-inbox.webp', route => { light = route })
    await page.route('**/images/phone-inbox-dark.webp', route => { dark = route })
    await showPhone(page)
    await tab('Home').press('ArrowRight')
    await expect.poll(() => Boolean(light)).toBe(true)
    await page.emulateMedia({ colorScheme: 'dark' })
    await expect.poll(shown).toBe('/images/phone-dark.webp')
    await light.fulfill({ path: join(out, 'images/phone-inbox.webp') })
    await expect.poll(() => Boolean(dark)).toBe(true)
    assert.equal(await tab('Home').getAttribute('aria-pressed'), 'true')
    await expect(image).toHaveAttribute('alt', /^Home:/)
    await dark.fulfill({ path: join(out, 'images/phone-inbox-dark.webp') })
    await expect.poll(shown).toBe('/images/phone-inbox-dark.webp')
    await expect(tab('Inbox')).toHaveAttribute('aria-pressed', 'true')
    await expect(tab('Inbox')).toBeFocused()
    await expect(image).toHaveAttribute('alt', /^Inbox:/)
  }))

  test('The phone demo reveals keyboard focus but keeps the page still on a tap', () => withPage({
    viewport: { width: 320, height: 568 }, hasTouch: true, isMobile: true, reducedMotion: 'reduce',
  }, async page => {
    const frame = page.locator('.phone-device'), shortcut = frame.locator('.phone-inbox')
    const tab = name => frame.getByRole('button', { name, exact: true })
    const showShortcut = () => shortcut.evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' }))
    await showPhone(page)
    await shortcut.focus()
    await showShortcut()
    await expect(tab('Inbox')).not.toBeInViewport()
    await page.keyboard.press('Enter')
    await expect(tab('Inbox')).toHaveAttribute('aria-pressed', 'true')
    await expect(tab('Inbox')).toBeFocused()
    await expect(tab('Inbox')).toBeInViewport({ ratio: 1 })
    await page.keyboard.press('Home')
    await expect(shortcut).toBeVisible()
    await showShortcut()
    const top = await page.evaluate(() => scrollY)
    await shortcut.tap()
    await expect(tab('Inbox')).toHaveAttribute('aria-pressed', 'true')
    assert.equal(await page.evaluate(() => scrollY), top)
    await page.keyboard.press('ArrowRight')
    await expect(tab('Jobs')).toHaveAttribute('aria-pressed', 'true')
    await expect(tab('Jobs')).toBeFocused()
    await expect(tab('Jobs')).toBeInViewport({ ratio: 1 })
  }))

  test('The phone demo keeps the last choice after swipes and quick taps', () => withPage({
    viewport: { width: 320, height: 720 }, hasTouch: true, isMobile: true,
  }, async page => {
    const frame = page.locator('.phone-device'), screen = frame.locator('.phone-screen')
    const swipe = (dx, dy) => screen.evaluate((el, [x, y]) => {
      const point = { pointerType: 'touch', isPrimary: true, pointerId: 1 }
      el.dispatchEvent(new PointerEvent('pointerdown', point))
      el.dispatchEvent(new PointerEvent('pointerup', { ...point, clientX: x, clientY: y }))
    }, [dx, dy])
    const active = name => expect(frame.locator('[aria-pressed=true]')).toHaveAccessibleName(name)
    await showPhone(page)
    await active('Home')
    await swipe(-110, 4)
    await active('Inbox')
    await swipe(96, 1)
    await active('Home')
    await swipe(-65, 150)
    await active('Home')
    await frame.locator('.phone-tabs button').evaluateAll(buttons => [1, 4, 2, 3].forEach(i => buttons[i].click()))
    await active('Usage')
    await expect(frame.locator('img')).toHaveAttribute('src', '/images/phone-usage.webp')
  }))

  test('The phone demo still works when one view or one mark is unavailable', () => withPage({
    viewport: { width: 390, height: 844 }, colorScheme: 'light', missing: /^\/(images\/phone-usage\.webp|marks\/devin\.svg)$/,
  }, async page => {
    const frame = page.locator('.phone-device')
    await showPhone(page)
    await frame.getByRole('button', { name: 'Usage' }).click()
    await expect(page.locator('.phone-preview figcaption')).toContainText('could not load')
    await expect(frame.locator('.phone-motion')).toBeHidden()
    await expect(frame.locator('img')).toHaveAttribute('src', '/images/phone.webp')
    await frame.getByRole('button', { name: 'Jobs' }).click()
    await expect(frame.locator('[aria-pressed=true]')).toHaveAccessibleName('Jobs')
    await expect(page.locator('.phone-preview figcaption')).toContainText('read-only')
  }))

  test('The story raster is pinned to the original SVG and shares its mark order', () => {
    const sheet = readFileSync(at('logos.svg')), raster = readFileSync(at('story-logos.67746f1c.webp'))
    const digest = bytes => createHash('sha256').update(bytes).digest('hex')
    // Regenerate from logos.svg with Inkscape at 512×512, quantize the RGBA sheet
    // to 256 colors without dithering, then encode the result as lossless WebP.
    // Keep the exact source and asset hashes and the content-addressed URL in sync.
    assert.equal(digest(sheet), 'e3f668196443961e4b0f584972afcd846634ad14bc14beb5b9503e36902eae3c')
    assert.equal(digest(raster), '67746f1c891b52fcbb2241b2107a569ba2118c11118685da964f8b8bcbcb6d5d')
    assert.ok(raster.length < 40000, 'keep the full-resolution sheet small on first load')
    assert.deepEqual([...sheet.toString().matchAll(/<view id="([\w-]+)"/g)].map(m => m[1]),
      [...readFileSync(at('index.html'), 'utf8').matchAll(/data-mark="([\w-]+)"/g)].map(m => m[1]))
  })

  test('Provider beads load only the raster sheet, even without the shared SVG, and rebuild on history restore', () => withPage({ ...phone, reducedMotion: 'reduce', missing: /^\/logos\.svg$/ }, async page => {
    const ready = async () => {
      await expect.poll(() => page.evaluate(() => window.beadTrace.last)).toBeGreaterThan(0)
      assert.equal(await page.evaluate(() => window.beadTrace.vectors), 0, 'do not draw the shared vector resource into any canvas')
      assert.ok(await page.evaluate(() => window.beadTrace.crops >= document.querySelectorAll('[data-mark]').length))
      assert.ok(await page.evaluate(() => {
        const atlas = window.beadTrace.atlas, c = atlas.getContext('2d')
        return [...document.querySelectorAll('[data-mark]')].every((_, i) => {
          const x = i % 8 * 128, y = Math.floor(i / 8) * 128
          const background = c.getImageData(x + 64, y + 16, 1, 1).data
          const ink = c.getImageData(x + 30, y + 30, 68, 68).data
          return ink.some((v, j) => v !== background[j % 4])
        })
      }), 'each bead has distinct mark pixels')
    }
    await ready()
    // A synthetic damaged detached atlas: retain the bead circles but erase their marks.
    const damageAndRestore = async event => {
      const before = await page.evaluate(async event => {
        const trace = window.beadTrace, atlas = trace.atlas, context = atlas.getContext('2d')
        trace.before = atlas.toDataURL()
        context.fillStyle = getComputedStyle(document.documentElement).getPropertyValue('--bead')
        for (let y = 0; y < atlas.height; y += 128) for (let x = 0; x < atlas.width; x += 128) context.fillRect(x + 26, y + 26, 76, 76)
        if (trace.before === atlas.toDataURL()) throw new Error('test did not damage the marks')
        const previous = trace.last
        if (event === 'pageshow') {
          const restored = new Event('pageshow')
          Object.defineProperty(restored, 'persisted', { value: true })
          dispatchEvent(restored)
        } else if (event === 'visibilitychange') {
          // Model a hidden document whose backing atlas was lost. A hidden page
          // must not enqueue a rebuild, and showing it must restore exact pixels.
          Object.defineProperty(document, 'hidden', { configurable: true, value: true })
          const crops = trace.crops
          try {
            document.dispatchEvent(new Event(event))
            await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))
            if (trace.crops !== crops) throw new Error('hidden rebuild')
          } finally {
            delete document.hidden
          }
          document.dispatchEvent(new Event(event))
        } else {
          const target = event === 'film-contextrestored' ? document.querySelector('.map canvas') : atlas
          target.dispatchEvent(new Event('contextrestored'))
        }
        return previous
      }, event)
      await expect.poll(() => page.evaluate(() => window.beadTrace.last)).toBeGreaterThan(before)
      await expect.poll(() => page.evaluate(() => window.beadTrace.atlas.toDataURL() === window.beadTrace.before)).toBe(true)
    }
    for (const event of ['pageshow', 'visibilitychange', 'contextrestored', 'film-contextrestored']) await damageAndRestore(event)
    // A moving film keeps requesting frames while the next sheet is being painted.
    await page.getByRole('button', { name: 'Show it moving' }).click()
    await damageAndRestore('pageshow')
    assert.equal(await page.evaluate(() => window.beadTrace.partial), false, 'never draw a partly painted sheet')
    await page.goto('/docs')
    await page.goBack()
    await ready()
    await page.reload()
    await ready()
  }, `const draw = CanvasRenderingContext2D.prototype.drawImage
    window.beadTrace = { vectors: 0, crops: 0, last: 0, partial: false }
    CanvasRenderingContext2D.prototype.drawImage = function (source, ...args) {
      const trace = window.beadTrace
      if (source instanceof HTMLImageElement) {
        const path = new URL(source.src).pathname
        if (path === '/logos.svg') trace.vectors++
        if (path === '/story-logos.67746f1c.webp' && args.length === 8) trace.crops++
      }
      if (source instanceof HTMLCanvasElement && source.width === 128 && source.height === 128 && this.canvas.width === 1024 && args.length === 2) {
        trace.atlas = this.canvas
        const last = document.querySelectorAll('[data-mark]').length - 1
        trace.painting = args[0] !== last % 8 * 128 || args[1] !== Math.floor(last / 8) * 128
        if (!trace.painting) trace.last++
      }
      if (source === trace.atlas && trace.painting) trace.partial = true
      return draw.call(this, source, ...args)
    }`))

  test('With very large letters the name keeps clear of the button', () => withPage({ viewport: { width: 250, height: 440 } }, async page => {
    const name = await page.locator('.top .name').evaluate(el => {
      const words = document.createRange()
      words.selectNodeContents(el)
      return words.getBoundingClientRect().right
    })
    assert.ok(name < (await page.locator('.top .button').boundingBox()).x)
  }))

  for (const [width, height] of [[430, 390]]) test(`The provider map follows scrolling only while in view at ${width} by ${height}`, () => withPage({
    viewport: { width, height }, reducedMotion: 'no-preference', hasTouch: true,
  }, async page => {
    await expect(page.locator('.hole.live')).toHaveCount(4)
    const map = page.locator('.map canvas')
    const start = await map.evaluate(el => el.getBoundingClientRect().top + scrollY)
    const go = offset => page.evaluate(top => scrollTo({ top, behavior: 'instant' }), start + offset)
    const labels = () => map.evaluate(el => el.frame.labels)
    await go(60 - height)
    await page.waitForTimeout(1100) // A pause as the first sliver enters must not finish the map.
    assert.equal(await labels(), 0)
    await go(-height * .1)
    await expect(map).toBeInViewport({ ratio: 1 })
    assert.ok(await loopDrawn(map))
    await go(height * .34)
    await expect.poll(labels).toBeGreaterThan(0)
    const midway = await labels()
    assert.ok(midway < 1)
    await expect(map).toBeInViewport({ ratio: 1 })
    await page.waitForTimeout(500)
    assert.equal(await labels(), midway)
    await go(height * .7)
    await expect.poll(labels).toBe(1)
    await expect(map).toBeInViewport({ ratio: 1 })
    assert.ok(await map.evaluate(el => el.frame.modelsEnd < el.frame.computersStart), 'the group names stay apart')
    await go(height * .34)
    await expect.poll(labels).toBe(midway)
    await go(-height * .1)
    await expect.poll(labels).toBe(0)
    await page.locator('.words summary').first().focus()
    await page.keyboard.press(browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab')
    await expect(page.locator('details[aria-label="Spool graph"] summary')).toBeFocused()
  }, providerFrames))

  for (const [width,height] of [[320,568],[390,844],[430,932]]) test(`One mobile stage keeps its words with the visual through the loop at ${width}px`, () => withPage({
    viewport:{width,height},reducedMotion:'no-preference',hasTouch:true,
  }, async page => {
    const canvas=page.locator('.stage canvas'),visual=page.locator('.stage-visual')
    await expect(page.locator('.story')).toHaveClass(/continuous/)
    await expect(page.locator('.stage canvas')).toHaveCount(1)
    await expect(page.locator('.words .hole canvas')).toHaveCount(0)
    await expect(page.locator('.hole canvas')).toHaveCount(1)
    await expect(page.getByRole('heading',{name:'Story details'})).toBeVisible()
    // The original semantic headings and lead paragraphs remain accessible,
    // but don't repeat the promotional chapters visually after the animation.
    assert.ok(await page.locator('.words .step').evaluateAll(steps=>steps.every(step=>
      ['h2','p'].every(sel=>{
        const el=step.querySelector(sel), r=el.getBoundingClientRect(), s=getComputedStyle(el)
        return r.width<=1&&r.height<=1&&s.position==='absolute'&&s.clipPath!=='none'&&!el.closest('[aria-hidden=true]')&&s.display!=='none'
      }))))
    await expect(page.locator('.step:has(.night) p a').first()).toBeHidden()
    await expect(page.locator('.step:has(.night) .key')).toBeHidden()
    for (const name of ['Room for all of them','A good night’s work','Then round the loop again'])
      await expect(page.getByRole('heading',{name,exact:true})).toHaveCount(1)
    assert.ok(await page.locator('.words .step').evaluateAll(steps=>{
      const a=steps[0].querySelector('h3').getBoundingClientRect(), b=steps[1].querySelector('summary').getBoundingClientRect()
      return b.bottom-a.top<210&&[...steps.slice(0,2)].every(step=>{
        const r=step.querySelector('summary').getBoundingClientRect()
        return r.height>=44&&r.left>=0&&r.right<=innerWidth+1
      })
    }), 'only the compact evidence controls remain visually after the rail')
    const hero=page.locator('.story > .step .hole canvas')
    await expect(hero).toBeVisible()
    await expect(page.locator('.story canvas')).toHaveCount(2)
    await expect.poll(()=>loopDrawn(hero)).toBe(true)
    await expect(page.locator('.story > .step .hole svg')).toBeHidden()
    const firstHero=await hero.evaluate(el=>el.toDataURL())
    await expect.poll(()=>hero.evaluate(el=>el.toDataURL())).not.toBe(firstHero)
    await expect(hero).toBeInViewport({ratio:1})
    assert.ok(await hero.evaluate(el=>el.parentElement.getBoundingClientRect().width>el.parentElement.getBoundingClientRect().height))
    // The same atlas supplying the real provider marks must be ready, not just empty beads.
    assert.ok(await hero.evaluate(el=>{
      const c=el.getContext('2d'),pixels=c.getImageData(0,0,el.width,el.height).data
      let colorful=0
      for(let i=0;i<pixels.length;i+=4) if(pixels[i+3]>200 && pixels[i]>pixels[i+2]+35 && pixels[i+1]<pixels[i]-25) colorful++
      return colorful>10
    }))
    const afterHero=()=>canvas.evaluate(el=>el.getBoundingClientRect().top>=document.querySelector('.story > .step').getBoundingClientRect().bottom)
    assert.ok(await afterHero())
    const anchors=await page.locator('.track').evaluate(el=>{
      const top=el.getBoundingClientRect().top+scrollY-document.querySelector('.top').getBoundingClientRect().bottom
      const travel=el.clientHeight-el.querySelector('.stage').clientHeight
      const plot=el.querySelector('.stage canvas').clientHeight-123
      const extra=plot>=160?3*plot/.552:0, base=travel-extra
      return [top,top+base/3,top+base*2/3,top+travel]
    })
    const captions=await page.locator('.step').evaluateAll(steps=>steps.map(step=>[step.querySelector('h1,h2').textContent,step.querySelector('p').textContent]))
    const caption=page.locator('.stage-caption')
    const scroll=async y=>page.evaluate(y=>scrollTo({top:y,behavior:'instant'}),y)
    const frame=()=>canvas.evaluate(el=>el.frame)
    let visualTop
    const at=async i=>{
      await scroll(anchors[i]);await expect(visual).toBeInViewport({ratio:1})
      await expect(caption.locator(':scope > h2')).toHaveText(captions[i][0])
      await expect(caption.locator(':scope > p')).toHaveText(captions[i][1])
      await expect(caption).toBeInViewport({ratio:1})
      assert.ok(await caption.evaluate((el,terminal)=>{
        const box=el.getBoundingClientRect(), visual=el.previousElementSibling.getBoundingClientRect(), stage=el.parentElement.getBoundingClientRect()
        const header=document.querySelector('.top').getBoundingClientRect(), first=document.querySelector('.words').getBoundingClientRect()
        const center=(visual.top+box.bottom)/2
        return box.top>=visual.bottom-1&&header.top>=-1&&stage.top>=header.bottom-1&&
          (terminal?stage.bottom<innerHeight-50:stage.bottom>=innerHeight-2)&&box.bottom<=innerHeight&&first.top>=stage.bottom-1&&
          Math.abs(center-(stage.top+stage.bottom)/2)<16
      },i===3), 'header, whole chapter and next section never overlap')
      await expect(page.locator('.top .button')).toBeInViewport({ratio:1})
      const y=await visual.evaluate(el=>el.getBoundingClientRect().top-el.parentElement.getBoundingClientRect().top)
      visualTop ??= y
      if(i!==3)assert.ok(Math.abs(y-visualTop)<=1,`chapter copy never shifts the picture: ${y} vs ${visualTop}`)
    }
    await scroll(anchors[0]-height*.25)
    await expect(page.locator('.top .button')).toBeInViewport({ratio:1})
    assert.ok(await page.locator('.stage').evaluate(el=>el.getBoundingClientRect().top>document.querySelector('.top').getBoundingClientRect().bottom))
    await at(0)
    await expect(hero).not.toBeInViewport()
    const restingHero=await hero.evaluate(el=>el.toDataURL())
    await expect.poll(()=>canvas.evaluate(el=>el.frame?.tilted)).toBeGreaterThan(10)
    await page.waitForTimeout(250)
    assert.equal(await hero.evaluate(el=>el.toDataURL()),restingHero,'the hero stops painting outside the viewport')
    await at(1)
    await expect.poll(async()=> (await frame()).labels).toBe(1)
    assert.ok(!(await frame()).graph)
    assert.ok(await canvas.evaluate(el=>el.frame.modelsEnd < el.frame.computersStart))
    // Sample both sides of the morph, and never draw both label systems together.
    const mid=anchors[1]+(anchors[2]-anchors[1])*.68
    await scroll(mid)
    await expect.poll(async()=>{const f=await frame();return !f.graph&&!f.labels}).toBe(true)
    const partial=await canvas.evaluate(el=>el.toDataURL())
    await page.waitForTimeout(700)
    assert.equal(await canvas.evaluate(el=>el.toDataURL()),partial)
    await expect(caption.locator(':scope > h2')).toHaveText(captions[2][0])
    await expect(caption).toBeInViewport({ratio:1})
    await at(2);await expect.poll(async()=> (await frame()).graph).toBe(1)
    assert.ok(!(await frame()).labels)
    const travel=await page.locator('.track').evaluate(el=>el.clientHeight-el.querySelector('.stage').clientHeight)
    await scroll(anchors[3]-(anchors[2]-anchors[1])*.15)
    await expect(caption.locator(':scope > h2')).toHaveText(captions[3][0])
    await expect.poll(()=>loopDrawn(canvas)).toBe(true)
    const crop=async()=>canvas.evaluate(el=>{
      const r=el.getBoundingClientRect(),v=el.parentElement.getBoundingClientRect(),scale=el.height/r.height
      const data=el.getContext('2d').getImageData(0,0,el.width,el.height).data
      let outside=0
      for(let y=0;y<el.height;y++)for(let x=0;x<el.width;x++)if(data[(y*el.width+x)*4+3]>16&&(y<Math.floor((v.top-r.top)*scale)-1||y>Math.ceil((v.bottom-r.top)*scale)+1))outside++
      return {outside,scene:v.height,backing:r.height,travel:document.querySelector('.track').clientHeight-document.querySelector('.stage').clientHeight}
    })
    const winding=await crop()
    assert.ok(winding.outside===0&&winding.scene<winding.backing&&Math.abs(winding.travel-travel)<=1)
    await at(3);await expect.poll(()=>loopDrawn(canvas)).toBe(true)
    const finalCrop=await crop()
    assert.ok(finalCrop.outside===0&&finalCrop.scene<winding.scene&&Math.abs(finalCrop.travel-travel)<=1)
    assert.ok(await canvas.evaluate(el=>{
      // Read actual painted pixels, not the larger backing canvas's box:
      // compacting the empty margins must never cut any bead or thread.
      const r=el.getBoundingClientRect(), v=el.parentElement.getBoundingClientRect(),scale=el.height/r.height
      const data=el.getContext('2d').getImageData(0,0,el.width,el.height).data
      let bottom=0,outside=0
      for(let y=0;y<el.height;y++) for(let x=0;x<el.width;x++) if(data[(y*el.width+x)*4+3]>16){
        bottom=Math.max(bottom,y)
        if(y<Math.floor((v.top-r.top)*scale)-1||y>Math.ceil((v.bottom-r.top)*scale)+1)outside++
      }
      const caption=document.querySelector('.stage-caption').getBoundingClientRect(), details=document.querySelector('.words h3').getBoundingClientRect()
      return outside===0&&caption.top-(r.top+bottom/scale)<60&&details.top-caption.bottom<65&&details.top<innerHeight&&
        Number.parseFloat(getComputedStyle(document.querySelector('.stage-caption p')).fontSize)>=16
    }), 'terminal loop, larger readable card and evidence are close together without clipping')
    await scroll(anchors[3]+height*.55)
    assert.ok(await page.locator('.stage').evaluate(el=>{
      const r=el.getBoundingClientRect()
      return r.bottom<innerHeight&&document.querySelector('.words').getBoundingClientRect().top>=r.bottom
    }), 'the rail releases naturally before the real chapter details')
    await expect(page.locator('.top .button')).toBeInViewport({ratio:1})
    await at(2);await expect.poll(async()=> (await frame()).graph).toBe(1)
    await scroll(mid);await expect.poll(()=>canvas.evaluate(el=>el.toDataURL())).toBe(partial)
    await at(1);await expect.poll(async()=> (await frame()).labels).toBe(1)
    await at(0);await expect.poll(async()=> (await frame()).tilted).toBeGreaterThan(10)
    await scroll(0);await expect.poll(afterHero).toBe(true)
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth+1))
    const disclosure=page.locator('.words summary').first()
    await disclosure.focus()
    await expect(disclosure).toBeInViewport({ratio:1})
    assert.ok(await disclosure.evaluate(el=>{
      const r=el.getBoundingClientRect()
      return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))&&
        r.top>=document.querySelector('.top').getBoundingClientRect().bottom-1
    }), 'focused disclosure is unobscured after the story')
    const tab=browser.browserType().name()==='webkit'?'Alt+Tab':'Tab'
    await page.keyboard.press(tab)
    const night=page.locator('details[aria-label="Spool graph"]'),nightSummary=night.locator('summary')
    await expect(nightSummary).toBeFocused()
    await nightSummary.press('Enter')
    await expect(night).toHaveAttribute('open','')
    await expect(night.locator('.key')).toBeVisible()
    const link=night.locator('p a').first()
    await expect(link).toBeVisible()
    await page.keyboard.press(tab);await expect(link).toBeFocused()
    await expect(night.locator('tbody tr')).toHaveCount(35)
    await nightSummary.focus();await nightSummary.press('Enter')
    await expect(night).not.toHaveAttribute('open','')
    await page.keyboard.press(tab)
    await expect(page.locator('.pool a[href="/docs/all-in#who-gets-the-next-job"]')).toBeFocused()
    await page.emulateMedia({reducedMotion:'reduce'});await expect(page.locator('.hole.live')).toHaveCount(4)
    await expect(page.locator('.stage canvas')).not.toBeVisible()
    await expect(page.locator('.top')).toHaveCSS('position','absolute')
    await expect(page.locator('.step').nth(1).locator('h2')).toHaveCSS('position','static')
    await expect(page.locator('details[aria-label="Spool graph"] summary')).toBeVisible()
    await expect(page.getByRole('heading',{name:'Story details'})).toBeHidden()
  },providerFrames))

  for (const [width,height] of [[320,568],[390,844],[430,932]]) test(`Chapter words fly into the picture and return with reversible scroll at ${width}px`,()=>withPage({
    viewport:{width,height},hasTouch:true,reducedMotion:'no-preference',
  },async page=>{
    const caption=page.locator('.stage-caption'),heading=caption.locator(':scope > h2')
    await expect(page.locator('.story > .step .hole canvas')).toBeVisible()
    const headings=await page.locator('.step').evaluateAll(steps=>steps.map(step=>step.querySelector('h1,h2').textContent))
    const copies=await page.locator('.step').evaluateAll(steps=>steps.map(step=>step.querySelector('p').textContent))
    const rail=await page.locator('.track').evaluate(el=>{
      const head=document.querySelector('.top').getBoundingClientRect().bottom
      const travel=el.clientHeight-el.querySelector('.stage').clientHeight,plot=el.querySelector('.stage canvas').clientHeight-123
      const extra=plot>=160?3*plot/.552:0
      return {start:el.getBoundingClientRect().top+scrollY-head,travel:travel-extra,extra}
    })
    const reading=()=>caption.evaluate(el=>{
      const card=el.getBoundingClientRect(), stage=el.parentElement.getBoundingClientRect(), head=document.querySelector('.top').getBoundingClientRect().bottom
      const old=el.querySelector('.caption-flight'), wash=el.querySelector('.caption-wash')
      const read=sel=>[...el.querySelectorAll(sel)].map(word=>{
        const r=word.getBoundingClientRect(), s=getComputedStyle(word)
        return {text:word.textContent,alpha:Number(s.opacity),y:s.transform==='none'?0:new DOMMatrixReadOnly(s.transform).m42,top:r.top,bottom:r.bottom,left:r.left,right:r.right}
      })
      return {title:el.querySelector(':scope > h2').textContent,copy:el.querySelector(':scope > p').textContent,
        oldTitle:old?.querySelector('h2')?.textContent??'',oldCopy:old?.querySelector('p')?.textContent??'',
        fresh:read(':scope > h2 span,:scope > p span'),old:old&&getComputedStyle(old).display!=='none'?read('.caption-flight span'):[],
        wash:wash?Number(getComputedStyle(wash).opacity):1,top:card.top,bottom:card.bottom,left:card.left,right:card.right,stage:stage.bottom,head,
        mask:getComputedStyle(el).overflow,aria:old?.getAttribute('aria-hidden'),track:el.closest('.track').getAttribute('aria-hidden')}
    })
    const go=async phase=>{
      await page.evaluate(y=>scrollTo({top:y,behavior:'instant'}),rail.start+rail.travel*phase/3+(phase>2?rail.extra:0))
      const whole=Math.floor(phase), f=phase-whole, flying=whole<3&&f>.22&&f<.82, p=Math.min(1,Math.max(0,(f-.22)/.60))
      const chapter=flying?whole+1:Math.round(phase)
      await expect(heading).toHaveText(headings[chapter])
      await expect.poll(async()=>Math.abs((await reading()).wash-(flying?1-.85*Math.sin(Math.PI*p):1))).toBeLessThan(.02)
      const r=await reading(), old=r.old.filter(w=>w.alpha>.12), fresh=r.fresh.filter(w=>w.alpha>.12)
      assert.equal(r.copy,copies[chapter])
      assert.equal(r.fresh.length,(headings[chapter]+' '+copies[chapter]).match(/\S+/g).length)
      assert.equal(r.track,'true');assert.equal(r.aria,'true')
      if(flying){assert.equal(r.oldTitle,headings[whole]);assert.equal(r.oldCopy,copies[whole]);assert.ok(r.mask==='visible')}
      else assert.equal(r.old.length,0)
      for(const word of [...old,...fresh])assert.ok(word.top>=r.head-1&&word.bottom<=r.stage+1&&word.left>=0&&word.right<=width+1,'no visible word runs into nav or next section')
      assert.ok(!old.some(a=>fresh.some(b=>a.bottom>b.top&&a.top<b.bottom&&a.right>b.left&&a.left<b.right)),'outgoing and incoming words never ghost over one another')
      assert.ok(Math.max(...[...old,...fresh].map(w=>w.alpha))>.3,'there is no blank transition dwell')
      return r
    }
    const first=await go(0)
    for(const chapter of [0,1,2]){
      const early=await go(chapter+.26), rise=await go(chapter+.42), cross=await go(chapter+.50), incoming=await go(chapter+.58), later=await go(chapter+.74), settled=await go(chapter+1)
      assert.ok(early.old.some(w=>w.alpha>.8))
      // The old words must actually leave the former card, not just change
      // a CSS property while remaining inside it. This fails the old design.
      assert.ok([rise,cross,incoming].some(r=>r.old.some(w=>w.alpha>.18&&w.y<-36&&w.bottom<r.top-8)), 'visible words fly behind the picture beyond the old card boundary')
      assert.ok(incoming.fresh.some(w=>w.alpha>.12&&w.y>12)&&later.fresh.some(w=>w.alpha>.8&&w.y<8))
      assert.ok(cross.wash<.3,'the rigid card deliberately lets go during the crossing')
      assert.equal(settled.wash,1);assert.equal(settled.old.length,0)
      assert.ok(settled.fresh.every(w=>w.alpha===1&&Math.abs(w.y)<.1))
      assert.ok(Math.abs(settled.bottom-settled.top-(first.bottom-first.top))<2)
      const again=await go(chapter+.58)
      assert.deepEqual([again.old.map(w=>[w.text,w.alpha,w.y]),again.fresh.map(w=>[w.text,w.alpha,w.y])],[incoming.old.map(w=>[w.text,w.alpha,w.y]),incoming.fresh.map(w=>[w.text,w.alpha,w.y])])
      const backwards=await go(chapter+.42)
      assert.deepEqual([backwards.old.map(w=>[w.text,w.alpha,w.y]),backwards.fresh.map(w=>[w.text,w.alpha,w.y])],[rise.old.map(w=>[w.text,w.alpha,w.y]),rise.fresh.map(w=>[w.text,w.alpha,w.y])])
    }
    await go(0);const last=await go(3);assert.ok(last.fresh.every(w=>w.alpha===1)&&last.old.length===0)
    await expect(page.locator('.top .button')).toBeInViewport({ratio:1})
    await page.emulateMedia({reducedMotion:'reduce'})
    await expect(caption).not.toBeVisible()
    await expect(page.locator('.words .step h2').first()).toHaveCSS('opacity','1')
  },providerFrames))

  test('The mobile rail still fits after the visible viewport changes', () => withPage({
    viewport:{width:320,height:568},reducedMotion:'no-preference',hasTouch:true,
  },async page=>{
    const stage=page.locator('.stage'),caption=page.locator('.stage-caption'),hero=page.locator('.story > .step .hole canvas')
    await expect(hero).toBeVisible()
    for (const height of [660,568]) {
      await page.setViewportSize({width:320,height})
      await expect.poll(()=>stage.evaluate(el=>Math.abs(el.clientHeight+document.querySelector('.top').getBoundingClientRect().height-innerHeight))).toBeLessThan(2)
      await stage.evaluate(el=>{
        const track=el.parentElement,r=track.getBoundingClientRect(),head=document.querySelector('.top').getBoundingClientRect().bottom
        scrollTo({top:r.top+scrollY-head+(track.clientHeight-el.clientHeight)*2/3,behavior:'instant'})
      })
      await expect(caption.locator(':scope > h2')).toHaveText('A good night’s work')
      await expect(caption).toBeInViewport({ratio:1})
      await expect(page.locator('.top .button')).toBeInViewport({ratio:1})
      assert.ok(await caption.evaluate(el=>el.getBoundingClientRect().bottom<=innerHeight&&el.previousElementSibling.getBoundingClientRect().bottom<=el.getBoundingClientRect().top+1))
    }
  },providerFrames))

  test('A late script resumes the same stage without changing the scroll distance', () => withPage({
    viewport: { width: 390, height: 844 }, reducedMotion: 'no-preference',
  }, async page => {
    let story
    await page.route('**/story.*.js', route => { story = route })
    await page.goto('about:blank')
    await page.goto('/', { waitUntil: 'commit' })
    await expect.poll(() => Boolean(story)).toBe(true)
    const map = page.locator('.map')
    await page.evaluate(() => document.fonts.ready)
    await map.evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' }))
    await expect.poll(() => map.locator('img').evaluate(img => img.naturalWidth)).toBeGreaterThan(0)
    await expect(map).toBeInViewport({ ratio: 1 })
    const proof = () => page.locator('#change').evaluate(el => el.getBoundingClientRect().top + scrollY)
    const before = await proof()
    await story.fallback()
    const canvas = page.locator('.stage canvas')
    await expect(canvas).toBeInViewport({ ratio: 1 })
    await expect.poll(()=>canvas.evaluate(el=>el.firstFrame?.marks)).toBeGreaterThan(10)
    await expect(page.locator('.stage canvas')).toHaveCount(1)
    await expect(page.locator('.words .hole canvas')).toHaveCount(0)
    await expect(page.locator('.story > .step .hole canvas')).toHaveCount(1)
    assert.ok(Math.abs(await proof() - before) <= 1, 'reserve the scroll distance before the script arrives')
  }, providerFrames))

  test('The tablet map keeps both rows of groups even when the loop uses fewer marks', () => withPage({
    viewport: { width: 768, height: 1024 }, reducedMotion: 'reduce',
  }, async page => {
    await expect(page.locator('.hole.live')).toHaveCount(4)
    const map = page.locator('.map canvas')
    await map.scrollIntoViewIfNeeded()
    const full = await page.locator('[data-mark]').count()
    assert.equal(await map.evaluate(el => el.frame.marks), full)
    assert.equal(await map.evaluate(el => el.frame.labels), 1)
    assert.equal(await page.locator('.hole canvas').last().evaluate(el => el.frame.marks), full / 2)
  }, providerFrames))

  for (const [what, options, first] of [
    ['a phone', { viewport: { width: 390, height: 844 } }],
    ['a phone with the letters at 125 %', { viewport: { width: 312, height: 675 } }],
    ['a phone with the letters at 150 %', { viewport: { width: 260, height: 480 } }],
    ['a phone that does not get the marks', { viewport: { width: 390, height: 844 }, missing: /logos|mark/ }],
    ['a phone from before round corners', { viewport: { width: 390, height: 844 } }, 'delete CanvasRenderingContext2D.prototype.roundRect'],
  ]) test(`The single stage moves with scroll on ${what}`, () => withPage(options, async page => {
    const canvas=page.locator('.stage canvas')
    await expect(page.locator('.story')).toHaveClass(/continuous/)
    const before=await canvas.evaluate(el=>el.toDataURL())
    await page.locator('.track').evaluate(el=>scrollTo({top:el.getBoundingClientRect().bottom+scrollY-innerHeight,behavior:'instant'}))
    await expect.poll(()=>canvas.evaluate(el=>el.toDataURL())).not.toBe(before)
    await expect(page.locator('.stage-visual')).toBeInViewport({ratio:1})
    await expect(page.locator('.stage canvas')).toHaveCount(1)
    await expect(page.locator('.words .hole canvas')).toHaveCount(0)
    if (options.missing) {
      await expect(page.locator('.story > .step .hole canvas')).toHaveCount(0)
      await expect(page.locator('.story > .step .hole svg')).toBeVisible()
    } else await expect(page.locator('.story > .step .hole canvas')).toHaveCount(1)
  }, first))

  for (const [width, colorScheme] of [[320, 'light'], [390, 'dark'], [1280, 'light'], [1280, 'dark']]) test(`Persistent agents share one neutral group at ${width}px in ${colorScheme}`, () => withPage({ viewport: { width, height: 844 }, colorScheme }, async page => {
    const section = page.locator('.works section').filter({ has: page.getByRole('heading', { name: 'Persistent agents', exact: true }) })
    await section.scrollIntoViewIfNeeded()
    await expect(section.locator('p')).toHaveText('One shared list of work, even when an agent lives in its own app. Each joins in the way its maker supports.')
    assert.deepEqual(await section.locator('a').evaluateAll(links => links.map(a => [...a.childNodes].filter(n => n.nodeType === Node.TEXT_NODE).map(n => n.textContent).join('').trim())), [
      'Claude Duet', 'OpenAI Dot', 'Instinct', 'Grok Bot', 'Devin Bot', 'Meta Muse',
    ])
    await expect(section.locator('.work-label, small')).toHaveCount(0)
    await expect(section).not.toContainText(/contribution (?:not yet )?recorded/i)
    const mark = section.locator('img[src="/images/instinct.webp"]')
    await expect(mark).toHaveCount(1)
    await mark.scrollIntoViewIfNeeded()
    await expect.poll(() => mark.evaluate(img => [img.naturalWidth, img.naturalHeight])).toEqual([135, 355])
    await expect(mark).toHaveCSS('object-fit', 'contain')
    await expect(mark).toHaveCSS('filter', colorScheme === 'dark' ? /invert\(1\)/ : 'none')
    const link = section.getByRole('link', { name: /^Instinct/ })
    await link.focus()
    await expect(link).toBeFocused()
    await expect(link).toHaveAttribute('href', '/docs/persistent-agents#what-each-one-needs')
    assert.ok(await section.evaluate(el => [...el.querySelectorAll('a')].every(a => a.scrollWidth <= a.clientWidth + 1 && a.getBoundingClientRect().height >= 44)), 'the names must fit every link')
    const instinctTip = link.locator('.work-tip')
    await expect(instinctTip).toHaveText('Use its chat; verify a secure repository connection before handoff.')
    await expect(section.getByRole('link', { name: /^Claude Duet/ }).locator('.work-tip')).toHaveText('Use approved connections or a Claude Code handoff; verify PR access.')
    await expect(section.getByRole('link', { name: /^OpenAI Dot/ }).locator('.work-tip')).toHaveText('Connect the GitHub plugin to the approved repository; texting is separate.')
    await expect(section.getByRole('link', { name: /^Grok Bot/ }).locator('.work-tip')).toHaveText('Connect GitHub under Connect apps with approved repository scope.')
    await expect(section.getByRole('link', { name: /^Devin Bot/ }).locator('.work-tip')).toHaveText('Create a Bot and approve its GitHub connection for this repository.')
    await expect(section).not.toContainText('Give it a GitHub token')
    if (width <= 900) await expect(instinctTip).toBeHidden()
    else { await link.hover(); await expect(instinctTip).toHaveCSS('opacity', '1') }
    await expect(section.locator('a').filter({ hasText: 'Meta Muse' }).locator('.work-tip')).toHaveText('Connect GitHub under Connectors in its settings. Meta does not say if it may open pull requests.')
    const coding = page.locator('.works section').filter({ has: page.getByRole('heading', { name: 'Coding agents', exact: true }) })
    const claude = coding.getByRole('link', { name: /^Claude Code/ })
    await expect(claude.locator('.work-label')).toHaveCount(0)
    const tip = claude.locator('.work-tip')
    await expect(tip).toHaveText('Has finished jobs here. Spool reads what is left of its plan. --connect claude')
    if (width <= 900) await expect(tip).toBeHidden()
    else { await claude.hover(); await expect(tip).toHaveCSS('opacity', '1') }
  }))

  test('Tab shows the focused agent’s setup even with the pointer on another agent', () => withPage({
    viewport: { width: 1280, height: 844 }, reducedMotion: 'reduce',
  }, async page => {
    const agents = page.locator('.works section').first().getByRole('link')
    const first = agents.first(), next = agents.nth(1)
    await first.hover()
    await expect(first.locator('.work-tip')).toHaveCSS('opacity', '1')
    await first.focus()
    await page.keyboard.press(browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab')
    await expect(next).toBeFocused()
    await expect(next.locator('.work-tip')).toHaveCSS('opacity', '1')
    await expect(first.locator('.work-tip')).toHaveCSS('opacity', '0')
  }))

  test('Less motion means none, until somebody asks for it', () => withPage({ viewport: { width: 390, height: 844 }, reducedMotion: 'reduce' }, async page => {
    await expect(page.locator('.story canvas.seen').first()).toHaveCSS('opacity', '1')
    await expect(page.locator('html')).toHaveCSS('scroll-behavior', 'auto')
    assert.deepEqual(await moving(page), [false, false, false, false])
    await page.getByRole('button', { name: 'Show it moving' }).click()
    assert.deepEqual(await moving(page), [true, true, false, true])
  }))

  test('A phone can say what it does with the page', () => withPage({ viewport: { width: 390, height: 844 }, reducedMotion: 'reduce' }, async page => {
    await page.goto('/look')
    const said = page.locator('body > div:last-child')
    await expect(said).toContainText('Done', { timeout: 20_000 })
    for (const line of [/^Less motion: asked for/m, /^Window: 390 by 844/m, /^Letters: here/m, /^Drawn: \d+ times a second/m, /^Story: 4 pictures, drawn 0, 0, /m, /^Wrong: nothing/m]) {
      await expect(said).toContainText(line)
    }
  }))

  test('The desktop keeps the static drawings if the story script never arrives', () => withPage({
    viewport: { width: 1440, height: 900 }, missing: /^\/story\./,
  }, async page => {
    await expect(page.locator('.hole:visible')).toHaveCount(4)
    await expect(page.locator('#story > .step .hole svg')).toBeInViewport()
  }))

  for (const viewport of [phone.viewport, { width: 1440, height: 900 }]) test(`Without a script each part has its finished picture at ${viewport.width}px`, () => withPage({ viewport, javaScriptEnabled: false }, async page => {
    for (const hole of await page.locator('.hole').all()) {
      assert.ok(await hole.isVisible())
      await hole.scrollIntoViewIfNeeded()
      const { width, height } = await hole.locator('noscript img, :scope > svg, :scope > picture img').last().boundingBox()
      assert.ok((viewport.width === 390 ? width === 390 : width >= 480) && height > 150, `${width} by ${height}`)
    }
    for (const img of await page.locator('.hole img').all()) await expect.poll(() => img.evaluate(el => el.naturalWidth)).toBeGreaterThan(700)
    // A <use> can have a full-size box but no painted strokes in its shadow tree.
    for (const loop of await page.locator('.words .hole svg, .story > .step .hole noscript img').all()) {
      const blue = await page.evaluate(async png => {
        const picture = await createImageBitmap(new Blob([Uint8Array.from(png)], {type: 'image/png'}))
        const ctx = document.createElement('canvas').getContext('2d')
        ctx.drawImage(picture, 0, 0, 64, 32)
        const pixels = ctx.getImageData(0, 0, 64, 32).data
        return pixels.filter((v, i) => i % 4 === 2 && v > pixels[i - 2] + 60).length
      }, [...await loop.screenshot()])
      assert.ok(blue > 40, `Only ${blue} blue pixels in the loop`)
    }
  }))

  test('Local model examples name their serving runtime and retain honest marks', () => withPage({ viewport: { width: 320, height: 844 }, colorScheme: 'dark' }, async page => {
    const models = page.locator('.works section').filter({ has: page.getByRole('heading', { name: 'Models', exact: true }) })
    await expect(models.locator('p')).toHaveText('Model services, gateways, local and cloud compute.')
    const plain = readFileSync(join(out, 'llms.txt'), 'utf8')
    for (const [name, mark, model] of [['DeepSeek','deepseek','deepseek-r1'], ['Qwen','qwen','qwen4'], ['Mistral','mistral','mistral-small3.2'], ['Gemma','gemma','gemma3'], ['Nemotron','nvidia','nemotron-3.5-lightning']]) {
      const row = models.getByRole('link', { name: new RegExp('^' + name) })
      await expect(row).toHaveCount(1)
      await expect(row).toHaveAttribute('href', '/docs/providers#local-models')
      await row.scrollIntoViewIfNeeded()
      const image = row.locator('img')
      const file=mark+(mark==='nvidia'?'.png':'.svg')
      await expect(image).toHaveAttribute('src', '/marks/' + file)
      await expect.poll(() => image.evaluate(img => img.naturalWidth)).toBeGreaterThan(0)
      assert.deepEqual(readFileSync(join(out, 'marks', file)), readFileSync(at((mark==='nvidia'?'../brand/website-marks/':'../desktop/public/brands/') + file)))
      assert.ok(await row.evaluate(el => {const r=el.getBoundingClientRect();return el.scrollWidth<=el.clientWidth&&r.left>=0&&r.right<=innerWidth+1}),name+' cannot fit at phone width')
      const evidence=plain.split('\n').find(line=>line.startsWith('- '+name+': '))
      assert.ok(evidence?.includes('Ollama: `'+model+'`. Not separately tested in Spool.'),name+' preserves local runtime and test evidence')
    }
  }))

  test('The example factory uses the app capture and the shipped product marks', async () => {
    const { factoryIllustration } = await import('./factory-illustration.mjs')
    const data = JSON.parse(readFileSync(at('factory-loop.json')))
    const brand = id => readFileSync(at('../desktop/public/brands/' + id + '.svg'), 'utf8')
    const { figure, sidebar, marks } = factoryIllustration(data)
    const drawings = figure + sidebar
    assert.equal(data.version, '0.1.44')
    assert.equal(marks.length, 12)
    for (const id of marks) assert.equal(readFileSync(join(out, 'marks', id + '.svg'), 'utf8'), brand(id))
    assert.equal([...drawings.matchAll(/<img [^>]*loading="lazy"/g)].length, 17)
    assert.ok(!drawings.includes('data:font') && !drawings.includes('https://') && !drawings.includes('<animate'))
    for (const edit of [
      d => { d.beads[0].seat = d.beads[1].seat },
      d => { d.beads[0].mark = '../elsewhere' },
      d => { d.beads.at(-1).count = 1 },
      d => { d.rings[0].left[0] = 101 },
    ]) {
      const copy = structuredClone(data)
      edit(copy)
      assert.throws(() => factoryIllustration(copy), /Review the example factory/)
    }
  })

  test('The example factory moves distinct marks only while visible, and can be paused', () => withPage(phone, async page => {
    const figure = page.locator('.factory-illustration'), beads = figure.locator('.factory-bead')
    const marks = () => beads.evaluateAll(items => items.map(el => el.getAttribute('transform')).join(';'))
    await expect(figure).toContainText('18 jobs in an example factory')
    await expect(beads).toHaveCount(9)
    await expect(figure.locator('.factory-report')).toHaveCount(3)
    await expect(figure.locator('.factory-report text')).toHaveCount(0)
    assert.deepEqual(await beads.locator('text').allTextContents(), ['4', '3', '4', '3', '2', '2'])
    assert.deepEqual(await beads.locator('img').evaluateAll(items => items.map(el => el.getAttribute('src'))),
      ['codex','devin','claude-code','antigravity','qwen','grok','chatgpt-dot','claude-duet','instinct'].map(id => '/marks/' + id + '.svg'))
    // Check a whole turn, including the crossing, against the recorded Home positions and bead size.
    const distances = await figure.evaluate(el => {
      const front = el.querySelector('.factory-front'), rear = el.querySelector('.factory-rear')
      const turn = front.getTotalLength(), length = turn + rear.getTotalLength()
      const point = at => at < turn ? front.getPointAtLength(at) : rear.getPointAtLength(length - at)
      const beads = [...el.querySelectorAll('.factory-bead')]
      let clearance = Infinity, drift = 0
      for (let step = 0; step < 360; step++) {
        const spots = beads.map(b => point(length * ((Number(b.dataset.phase) + step / 360) % 1)))
        spots.forEach(({ x, y }, i) => {
          const { e, f } = beads[i].transform.baseVal.getItem(0).matrix
          if (!step) drift = Math.max(drift, Math.hypot(x - e, y - f))
          for (const p of spots.slice(0, i)) clearance = Math.min(clearance, Math.hypot(x - p.x, y - p.y))
        })
      }
      const diameter = Math.max(...beads.map(b => {
        const circle = b.querySelector('circle')
        return 2 * circle.r.baseVal.value + (b.classList.contains('factory-report') ? 1 : 0)
      }))
      return { clearance, drift, diameter }
    })
    assert.ok(distances.drift < .3 && distances.clearance > distances.diameter, JSON.stringify(distances))
    const initial = await marks()
    await wait(150)
    assert.equal(await marks(), initial, 'no offscreen animation')
    await figure.scrollIntoViewIfNeeded()
    await expect.poll(marks).not.toBe(initial)
    await expect.poll(() => beads.locator('img').evaluateAll(items => items.every(el => el.naturalWidth > 0))).toBe(true)
    await figure.getByRole('button', {name: 'Pause motion'}).click()
    const stopped = await marks()
    await wait(150)
    assert.equal(await marks(), stopped)
    await figure.getByRole('button', {name: 'Resume motion'}).click()
    await expect.poll(marks).not.toBe(stopped)
    await page.locator('footer').scrollIntoViewIfNeeded()
    await wait(150)
    const away = await marks()
    await wait(150)
    assert.equal(await marks(), away, 'offscreen animation stops')
    await figure.scrollIntoViewIfNeeded()
    await expect.poll(marks).not.toBe(away)
    await page.emulateMedia({ reducedMotion: 'reduce' })
    await expect(figure.locator('.factory-pause')).toBeHidden()
    const still = await marks()
    await wait(150)
    assert.equal(await marks(), still, 'changing the motion preference stops playback')
  }))

  // Native disclosure only: true monospaced characters, not stretched artwork.
  for (const width of [320, 375, 390, 1280]) for (const reducedMotion of ['reduce', 'no-preference']) {
    test(`The hidden SF note fits at ${width}px (${reducedMotion})`, async () => {
      const requests=[]
      await withPage({ viewport:{width,height:800}, javaScriptEnabled:false, hasTouch:width<760, reducedMotion, requests }, async page => {
        const footer=page.locator('footer'), egg=footer.locator('.footer-egg'), summary=egg.locator(':scope > summary')
        const note=egg.locator('.footer-terminal'), art=note.locator('pre')
        const destinations=()=>footer.locator('nav a').evaluateAll(links=>links.map(link=>link.getAttribute('href')))
        const before=await destinations()
        await expect(summary).toHaveAccessibleName('Discover a hidden note from Spool')
        await expect(summary.locator('.huge')).toHaveText('spool')
        await expect(note).toBeHidden()
        await summary.evaluate(el=>el.scrollIntoView({behavior:'instant',block:'center'}))
        await summary.focus()
        await summary.press('Enter')
        await expect(note).toBeVisible()
        await expect(art).toHaveAttribute('aria-hidden','true')
        const rows=(await art.textContent()).split('\n')
        assert.equal(rows.length,13)
        assert.ok(rows.slice(-3).every(r=>/^ {6,12}[@#+.:]+$/.test(r)), 'descender sits below p, not the infinity')
        assert.ok(rows.join('').includes('@')&&rows.join('').includes('+')&&rows.join('').includes('*'), 'wordmark preserves texture and crossed strands')
        await expect(art).toHaveCSS('text-align','left')
        await expect(note).toContainText('SF = software factories.')
        await expect(note).toContainText('A nod to San Francisco.')
        await expect(note.getByRole('math')).toHaveAccessibleName('Weighted sum of accepted, valid outcomes')
        await expect(note.getByRole('math')).toHaveText('V(x,T) = ∑i∈U wiAi(x,T)Li(T)')
        await expect(note.getByRole('link',{name:'The verification principle'})).toHaveAttribute('href','/docs/verification-principle')
        const fit=await note.evaluate(el=>{
          const n=el.getBoundingClientRect(),a=el.querySelector('pre'),r=a.getBoundingClientRect(),style=getComputedStyle(a)
          const eq=el.querySelector('.sf-equation')
          const canvas=document.createElement('canvas').getContext('2d');canvas.font=style.font
          const chars=Math.max(...a.textContent.split('\n').map(line=>line.length))
          const charWidth=canvas.measureText('M').width
          return {fits:n.left>=0&&n.right<=innerWidth&&r.left>=n.left&&r.right<=n.right&&el.scrollWidth<=el.clientWidth+1&&eq.scrollWidth<=eq.clientWidth+1,
            mono:Math.abs(charWidth-canvas.measureText('.').width)<.05&&Math.abs(r.width-chars*charWidth)<1,
            transform:style.transform,transition:style.transitionDuration}
        })
        assert.ok(fit.fits&&fit.mono, JSON.stringify(fit))
        assert.equal(fit.transform,'none')
        assert.equal(fit.transition,'0s')
        assert.deepEqual(requests.filter(path=>path.startsWith('/factory/')),[])
        await summary.focus()
        await summary.press('Space')
        await expect(note).toBeHidden()
        await expect(summary).toBeFocused()
        assert.deepEqual(await destinations(),before)
        if(width<760){
          await summary.evaluate(el=>el.scrollIntoView({behavior:'instant',block:'center'}))
          const target=await summary.boundingBox()
          assert.ok(target&&target.width>=44&&target.height>=44&&target.x>=0&&target.x+target.width<=width)
          await summary.tap()
          await expect(note).toBeVisible()
          await summary.evaluate(el=>el.scrollIntoView({behavior:'instant',block:'center'}))
          await summary.tap()
          await expect(note).toBeHidden()
        }
      })
    })
  }

  for (const options of [{...phone, reducedMotion: 'reduce'}, {...phone, javaScriptEnabled: false}, {viewport: {width: 320, height: 780}, colorScheme: 'dark', reducedMotion: 'reduce'}]) test(`The factory keeps its static marks and accessible resource rings with ${JSON.stringify(options)}`, () => withPage(options, async page => {
    const figure = page.locator('.factory-illustration'), beads = figure.locator('.factory-bead')
    await figure.scrollIntoViewIfNeeded()
    const marks = () => beads.evaluateAll(items => items.map(el => el.getAttribute('transform')).join(';'))
    const before = await marks()
    await wait(150)
    assert.equal(await marks(), before)
    await expect(figure.locator('.factory-pause')).toBeHidden()
    const sidebar = page.getByRole('group', { name: 'Example resource sidebar' })
    await sidebar.scrollIntoViewIfNeeded()
    const ring = sidebar.locator('summary')
    await expect(ring).toHaveCount(8)
    await expect(sidebar.locator('.factory-hint')).toContainText('Demo sidebar')
    await expect(ring.nth(0).locator('.factory-ring-value')).toHaveCount(2)
    await expect(ring.nth(1).locator('.factory-ring-track')).toHaveCount(1)
    await expect(ring.nth(1).locator('.factory-ring-value')).toHaveCount(0)
    await expect(ring.nth(7).locator('.factory-unread')).toHaveCount(1)
    for (const control of await ring.all()) {
      const {width, height, x} = await control.boundingBox()
      assert.ok(width >= 44 && height >= 44 && x >= 0 && x + width <= options.viewport.width)
    }
    await expect(ring.locator('img')).toHaveCount(8)
    await expect.poll(() => ring.locator('img').evaluateAll(items => items.every(el => el.naturalWidth > 0))).toBe(true)
    await ring.first().focus()
    await expect(ring.first()).toBeFocused()
    await ring.first().press('Enter')
    await expect(sidebar.locator('details[open]')).toContainText('Demo sidebar. Claude, Weekly: 54% left, 5 hours: 81% left')
    await ring.nth(2).click()
    await expect(sidebar.locator('details').nth(2)).toHaveAttribute('open', '')
    await expect(sidebar.locator('details').nth(2)).toContainText('Codex, Weekly: 68% left')
    await ring.last().click()
    await expect(sidebar.locator('details').last()).toContainText('Gemma, no limit set')
    if (options.javaScriptEnabled !== false) {
      await ring.last().press('Escape')
      await expect(sidebar.locator('details[open]')).toHaveCount(0)
    }
  }))

  for (const [width, colorScheme, deviceScaleFactor] of [[320, 'dark', 2], [390, 'light', 1], [820, 'light', 2], [1440, 'dark', 2], [1440, 'light', 1]]) {
    test(`Example images fit at ${width}px, ${colorScheme}, ${deviceScaleFactor}x`, () => withPage({
      viewport: { width, height: 860 }, colorScheme, deviceScaleFactor, reducedMotion: 'reduce',
    }, async page => {
      const check = async (selector, name, pixels) => {
        const img = page.locator(selector + ' img')
        await img.scrollIntoViewIfNeeded()
        await expect(img).toBeVisible()
        await expect.poll(() => img.evaluate(img => img.complete && img.naturalWidth > 0)).toBe(true)
        await img.evaluate(img => img.decode())
        const actual = await img.evaluate(img => [new URL(img.currentSrc).pathname, img.naturalWidth, img.naturalHeight])
        const suffix = (width <= 900 && name !== 'fleet' ? '-narrow' : deviceScaleFactor > 1 ? '@2x' : '') + (colorScheme === 'dark' ? '-dark' : '')
        assert.deepEqual(actual, ['/images/workshop/' + name + suffix + '.webp', ...pixels])
        await expect(img).toHaveAttribute('loading', 'lazy')
        const rect = await img.boundingBox()
        assert.ok(Math.abs(rect.width / rect.height - pixels[0] / pixels[1]) < .01)
      }
      const plans = page.locator('.spools picture img')
      const reserved = await plans.evaluate(img => img.offsetHeight)
      await plans.scrollIntoViewIfNeeded()
      await plans.evaluate(img => img.decode())
      assert.ok(Math.abs(await plans.evaluate(img => img.offsetHeight) - reserved) <= 1, 'loading plans moved the model map')
      assert.equal(await plans.evaluate(img => new URL(img.currentSrc).pathname), colorScheme === 'dark' ? '/docs/images/spools-dark.svg' : '/docs/images/spools.svg')
      await check('.fleet-capture', 'fleet', [1156 * deviceScaleFactor, 839 * deviceScaleFactor])
      const map = page.locator('.fleet-capture picture')
      assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth))
      const zoom = page.getByLabel('Zoom map')
      if (width < 1000) {
        await zoom.check()
        assert.ok(await map.evaluate(el => el.scrollWidth > el.clientWidth))
        await map.focus()
        await map.press('ArrowRight')
        await expect.poll(() => map.evaluate(el => el.scrollLeft)).toBeGreaterThan(0)
        await zoom.uncheck()
        assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth))
      } else await expect(zoom).toBeHidden()
      const desktop = [1440 * deviceScaleFactor, 900 * deviceScaleFactor]
      await check('.views .live', 'live', width <= 900 ? [768,1782] : desktop)
      await page.locator('.views label[for=changes]').click()
      await check('.views .changes', 'changes', width <= 900 ? [820,1480] : desktop)
      await expect(page.locator('.views .live')).toBeHidden()
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    }))
  }

  // The build fixture above deliberately has a different date and count. A
  // historical example must stay on its own public receipt through refreshes.
  for (const width of [320, 390, 430, 1280]) for (const script of [false, true]) test(`The overnight evidence fits at ${width}px with script ${script} and keeps its own date`, () => withPage({
    viewport: { width, height: 800 }, reducedMotion: 'reduce', javaScriptEnabled: script,
  }, async page => {
    const night = page.locator('#change'), proof = night.locator('details')
    await expect(night.locator('.beside h2')).toHaveText('1,423 verified changes overnight')
    await expect(night.locator('.lede')).toHaveText(/Dec 22 to 23, 2026, 7 PM to 7 AM EST: 1,495/)
    await expect(night.locator('[data-latest-total], [data-latest-label], [data-latest-at]')).toHaveCount(0)
    assert.doesNotMatch(await page.locator('main').textContent(), /nobody was (awake|looking)/i)
    const earlier = page.locator('#night tbody')
    for (const [state, count] of Object.entries({ landed:19, nothing:8, broke:6, refused:2 }))
      await expect(earlier.locator(`[data-state="${state}"]`)).toHaveCount(count)
    await expect(earlier.locator('a[href$="/5644ec0"]')).toHaveCount(1)

    const picture = night.locator('.beside figure img')
    await picture.scrollIntoViewIfNeeded()
    await expect.poll(() => picture.evaluate(img => img.complete && img.naturalWidth > 0)).toBe(true)
    const hours = [118, 122, 47, 106, 73, 94, 282, 103, 50, 95, 283, 50]
    const marked = [113, 115, 28, 78, 0, 0, 172, 0, 0, 0, 172, 0]
    const prs = [6, 9, 9, 13, 30, 36, 46, 35, 34, 30, 30, 22]
    const alt = await picture.getAttribute('alt')
    assert.ok(alt.includes(hours.join(', ')) && alt.includes(marked.join(', ')) && alt.includes(prs.join(', ')))
    assert.equal(readFileSync(at('../docs/images/overnight-throughput.svg'), 'utf8'), overnight(true).svg)
    assert.equal(prs.reduce((sum, count) => sum + count, 0), 300)
    // Measure labels in the browser's own SVG text layout at the same scale as the image.
    assert.deepEqual(await picture.evaluate((image, svg) => {
      const node = new DOMParser().parseFromString(svg, 'image/svg+xml').documentElement
      const chart = document.importNode(node, true)
      Object.assign(chart.style, { position: 'fixed', left: '-10000px', width: '720px', height: '665px' })
      document.body.append(chart)
      try {
        const labels = [...chart.querySelectorAll('text')].map(text => text.getBBox())
        const inside = labels.every(box => box.x >= 0 && box.y >= 0 && box.x + box.width <= 720 && box.y + box.height <= 665)
        const overlap = labels.some((a, i) => labels.slice(i + 1).some(b =>
          a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height))
        return { inside, overlap, readable: 28 * image.getBoundingClientRect().width / 720 >= 10 }
      } finally {
        chart.remove()
      }
    }, overnight().svg), { inside: true, overlap: false, readable: true })
    // Count the actual marks, including partial rows, independently of the labels.
    assert.deepEqual(await picture.evaluate(async img => {
      await img.decode()
      const canvas = document.createElement('canvas')
      canvas.width = 720; canvas.height = 665
      const ctx = canvas.getContext('2d')
      ctx.drawImage(img, 0, 0, 720, 665)
      const pixels = ctx.getImageData(0, 0, 720, 665).data
      return Array.from({ length: 12 }, (_, i) => {
        let dots = 0, white = 0, green = 0
        const base = i < 6 ? 168 : 559, center = 120 * (i % 6) + 60
        for (let y = base; y >= base - 220; y -= 6) {
          const before = dots
          for (let x = center - 21; x <= center + 21; x += 6) {
            const at = 4 * (720 * y + x)
            if (pixels[at + 3] < 220) continue
            dots++
            if (pixels[at] > 220) white++
          }
          if (before === dots) break // Clear space before the printed number.
        }
        for (let x = center - 46; x < center + 46; x++) {
          const at = 4 * (720 * (base + 20) + x)
          if (pixels[at + 3] > 220 && pixels[at + 1] > 210 && pixels[at] < 150) green++
        }
        return [dots, white, green]
      })
    }), hours.map((count, i) => [count, marked[i], 2 * prs[i]]))

    await proof.locator('summary').press('Enter')
    await expect(proof).toHaveAttribute('open', '')
    const receipt = 'https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f'
    await expect(proof.locator('a[href*="numbers.json"]')).toHaveAttribute('href', receipt + '/numbers.json#L353-L430')
    await expect(proof.locator('a[href*="verified.tsv"]')).toHaveAttribute('href', receipt + '/verified.tsv?plain=1#L49-L348')
    await expect(night.locator('.beside figcaption')).toContainText('678')
    await expect(proof).toContainText('300 pull requests')
    await expect(proof).toContainText('72 commits')
    await expect(proof).toContainText('71 name no known agent')
    // One visible mark should not bring the entire sheet into a tall phone’s first load.
    await expect(night.locator('.turns img[src^="/marks/"]')).toHaveCount(5)
    const examples = await night.locator('.turns li').evaluateAll(items => items.map(item =>
      [item.querySelector('time').dateTime, item.querySelector('a').pathname.split('/').pop().slice(0, 8)]))
    assert.deepEqual(examples, [
      ['2026-12-22T19:00:06-05:00', '26dfc387'], ['2026-12-22T22:25:16-05:00', 'fb0372db'],
      ['2026-12-23T01:08:33-05:00', '5583703b'], ['2026-12-23T05:24:54-05:00', '6ed92d6a'],
      ['2026-12-23T06:15:59-05:00', '58cf9f32'],
    ])
    assert.ok(await night.evaluate(el => el.scrollWidth <= innerWidth))
  }))

  // Decode the frozen observed receipt independently from the runtime.
  const observedRows=(()=>{
    const blob=readFileSync(at('story.js'),'utf8').match(/observedReceipt=observedWork\("([A-Za-z0-9+/=]+)"\)/)[1]
    const bytes=Buffer.from(blob,'base64');let i=0,p=0,l=0
    const v=()=>{let n=0,b,k=0;do{b=bytes[i++];n+=(b&127)*2**k;k+=7}while(b>127);return n}
    const headers=Array.from({length:362},v),lands=headers.map(v),families=Array.from({length:385},v),ends=families.map(v),durations=families.map(v)
    let n=0;const rows=headers.map((h,k)=>{const calls=[];p+=h>>1;l+=lands[k];for(let j=0;j<1+(h&1);j++){const f=families[n],end=p-ends[n],start=end-durations[n++];calls.push([Math.floor(f/3),f%3,start,end])}return [p,l,calls]})
    assert.equal(i,bytes.length);assert.equal(n,385)
    return rows
  })()
  test('The observed receipt preserves all exact call intervals and local outcomes',()=>{
    const bytes=readFileSync(at('../brand/observed-local-spool-work.json')),receipt=JSON.parse(bytes)
    assert.equal(createHash('sha256').update(bytes).digest('hex'),'2ee79a6c4c9577fc06a2eb6107a0d0b33cf0b160e37907de73dc70fa45b8086d')
    const families=['Antigravity','Codex','Devin','GLM','Unidentified'],outcomes=['replied','stopped','rejected']
    assert.deepEqual(observedRows,receipt.jobs.map(j=>[j.local_passed_s,j.local_landed_s,j.calls.map(c=>[families.indexOf(c.family),outcomes.indexOf(c.outcome),c.start_s,c.end_s])]))
    assert.equal(observedRows.length,362)
    const calls=observedRows.flatMap(j=>j[2]);assert.equal(calls.length,385)
    assert.deepEqual(families.map((_,i)=>calls.filter(c=>c[0]===i).length),[151,143,68,10,13])
    assert.deepEqual(outcomes.map((_,i)=>calls.filter(c=>c[1]===i).length),[378,5,2])
    assert.ok(observedRows.every(([p,l,cs])=>p<=l&&cs.every(c=>0<=c[2]&&c[2]<c[3]&&c[3]<=p)))
    assert.equal(receipt.coverage.feed_truncated,true);assert.equal(receipt.coverage.feed_unreadable,1)
    assert.equal(receipt.kind,'observed_local_spool_improvement_calls')
  })
  test('The historical author-time receipt keeps every distinct landing and attribution separately',()=>{
    const raw=readFileSync(at('../brand/author-night-receipt.json')),receipt=JSON.parse(raw)
    assert.equal(createHash('sha256').update(raw).digest('hex'),'df14f84dfc4bc8e8e0978c9b161ff83b66a4ca4967f48e7d1ea5cb70af1a3383')
    assert.equal(receipt.receipt,'8a207767daf3aef9b9e6c990b1b7d9fe543beb8f')
    assert.equal(receipt.counted_source,'e87ed621e24a2e2729f0724cb1bc44bebac14bd2')
    const rows=receipt.events,groups=rows.flatMap(e=>e.groups)
    assert.equal(rows.length,301);assert.equal(receipt.checked_prs_by_github_merged_at,300)
    assert.equal(rows.reduce((n,e)=>n+e.distinct,0),1423);assert.equal(groups.length,332)
    assert.ok(rows.every(e=>e.groups.every(g=>g.first<=e.landing_second)))
    assert.equal(groups.filter(g=>g.first<0).reduce((n,g)=>n+g.count,0),114)
    assert.equal(rows.reduce((n,e)=>n+e.multi,0),2)
    assert.deepEqual(Array.from({length:9},(_,i)=>groups.filter(g=>g.lane===i).reduce((n,g)=>n+g.count,0)),[837,284,106,30,36,2,52,7,71])
    assert.deepEqual(Array.from({length:12},(_,i)=>rows.filter(e=>e.landing_second>=i*3600&&e.landing_second<(i+1)*3600).reduce((n,e)=>n+e.distinct,0)),[118,122,47,106,73,94,282,103,50,95,283,50])
  })
  const authorFrames=`
    const proto=CanvasRenderingContext2D.prototype, frames=new WeakMap()
    window.authorFrame = el=>frames.get(el)
    const {clearRect,beginPath,moveTo,lineTo,bezierCurveTo,roundRect,arc,fill,fillText}=proto
    proto.clearRect=function(...a){frames.set(this.canvas,{links:[],bars:[],dots:[],words:[],labelColors:{}});return clearRect.apply(this,a)}
    proto.beginPath=function(...a){this.lastPoint=this.lastArc=this.lastLine=null;return beginPath.apply(this,a)}
    proto.moveTo=function(...a){this.lastPoint=a;return moveTo.apply(this,a)}
    proto.lineTo=function(...a){this.lastLine=this.lastPoint&&!this.lastLine?[...this.lastPoint,...a]:null;return lineTo.apply(this,a)}
    proto.roundRect=function(...a){frames.get(this.canvas)?.bars.push(a);return roundRect.apply(this,a)}
    proto.bezierCurveTo=function(...a){const f=frames.get(this.canvas);if(f&&this.lastPoint)f.links.push([this.lastPoint[0],this.lastPoint[1],a[4],a[5]]);return bezierCurveTo.apply(this,a)}
    proto.arc=function(...a){this.lastArc=a.slice(0,3);return arc.apply(this,a)}
    proto.fill=function(...a){const f=frames.get(this.canvas);if(f&&this.lastArc)f.dots.push([...this.lastArc,this.globalAlpha]);return fill.apply(this,a)}
    proto.fillText=function(...a){const f=frames.get(this.canvas);if(f){f.words.push(String(a[0]));f.labelColors[String(a[0])]=this.fillStyle}return fillText.apply(this,a)}
  `
  for (const width of [320,390,393,430]) test(`The portrait Spool graph follows actual writer intervals and local outcomes at ${width}px`,()=>withPage({
    viewport:{width,height:width===320?568:844},reducedMotion:'reduce',colorScheme:width===320?'light':'dark'
  },async page=>{
    const hole=page.locator('.hole.night'),canvas=hole.locator('canvas'),heading=page.getByRole('heading',{name:'A good night’s work'})
    await heading.scrollIntoViewIfNeeded();await expect(canvas).toBeVisible()
    await expect.poll(()=>canvas.evaluate(el=>window.authorFrame(el)?.links.length)).toBe(747)
    const {frame,H}=await canvas.evaluate(el=>({frame:window.authorFrame(el),H:el.clientHeight}))
    const plot=H-123,project=t=>97+plot*t/41577
    const links=observedRows.flatMap(([p,l,cs])=>[[project(p),project(l)],...cs.map(c=>[project(c[3]),project(p)])])
    const durations=observedRows.flatMap(j=>j[2].map(c=>[project(c[2]),project(c[3])]))
    const key=a=>a[0]*10000+a[1]
    function exact(got,want){got.sort((a,b)=>key(a)-key(b));want.sort((a,b)=>key(a)-key(b));assert.equal(got.length,want.length);got.forEach((a,i)=>assert.ok(Math.abs(a[0]-want[i][0])<.02&&Math.abs(a[1]-want[i][1])<.02,JSON.stringify([a,want[i]])))}
    exact(frame.links.map(a=>[a[1],a[3]]),links)
    exact(frame.bars.map(a=>[a[1],a[1]+a[3]]),durations)
    assert.ok(frame.bars.every(a=>a[2]>0&&a[3]>0&&a[4]>0&&a[4]<=Math.min(a[2],a[3])/2+.001),'bars preserve true start/end and rounded geometry')
    const [pass,land]=[frame.links[0][0],frame.links[0][2]]
    assert.ok(land>pass&&land-pass<=14,'one landing rail with nearby pass knots')
    assert.ok(frame.links.slice(0,362).every(a=>a[0]===pass&&a[2]===land),'every local outcome reaches the same landing rail')
    const marks=[...new Set(observedRows.map(j=>j[0])),...new Set(observedRows.map(j=>j[1]))].map(project).sort((a,b)=>a-b)
    const dots=frame.dots.filter(a=>a[1]>=97&&a[1]<=97+plot).map(a=>a[1]).sort((a,b)=>a-b)
    assert.equal(dots.length,marks.length);dots.forEach((n,i)=>assert.ok(Math.abs(n-marks[i])<.02))
    assert.ok(frame.words.includes('385 calls')&&frame.words.includes('Spool graph')&&frame.words.includes('Landed'))
    const ink=await page.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue('--ink').trim())
    for(const label of ['385 calls','Spool graph','Landed'])assert.equal(frame.labelColors[label],ink)
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth))
    const table=page.locator('details[aria-label="Spool graph"]');await table.locator('summary').press('Enter')
    await expect(table.locator('tbody tr')).toHaveCount(35)
    await expect(table.getByRole('link',{name:'Earlier Dec 22 trace'})).toHaveAttribute('href','/images/night.webp')
    await expect(table.getByRole('link',{name:'Call evidence and lane names'})).toHaveAttribute('href','/docs/overnight#observed-local-work')
  },authorFrames))

  for(const [width,height] of [[320,568],[390,844],[430,932]])test(`The observed camera zooms and pans reversibly on the same graph at ${width}px`,()=>withPage({
    viewport:{width,height},hasTouch:true,reducedMotion:'no-preference'
  },async page=>{
    const canvas=page.locator('.stage canvas')
    await expect(page.locator('.story')).toHaveClass(/continuous/)
    const rail=await page.locator('.track').evaluate(el=>{
      const start=el.getBoundingClientRect().top+scrollY-document.querySelector('.top').getBoundingClientRect().bottom,travel=el.clientHeight-el.querySelector('.stage').clientHeight
      const h=el.querySelector('canvas').clientHeight-123,extra=3*h/.552
      return {start:start+(travel-extra)*2/3,extra,h,travel}
    })
    assert.ok(rail.extra<rail.h*5/.552*.65,'portrait night needs markedly less travel than before')
    assert.ok(rail.travel>rail.extra&&rail.extra>0)
    const go=async u=>{await page.evaluate(y=>scrollTo({top:y,behavior:'instant'}),rail.start+u*rail.extra);await expect(page.locator('.stage-caption > h2')).toHaveText('A good night’s work');await page.waitForTimeout(80);return canvas.evaluate(el=>({frame:window.authorFrame(el),pixels:el.toDataURL(),scroll:scrollY}))}
    const full=await go(0);assert.equal(full.frame.links.length,747)
    const otherMark=frame=>frame.dots.find(d=>d[1]>20&&d[1]<80&&d[2]>6)
    assert.equal(otherMark(full.frame)?.[3],1,'the whole overview shows the real Other lane')
    const first=await go(.2),mid=await go(.51),last=await go(.82),reverse=await go(.51)
    assert.ok(first.frame.links.length<747&&mid.frame.links.length<747&&last.frame.links.length<747)
    // The close-up follows the genuine continuous, dense 48-call hour without changing the clock.
    const allCalls=observedRows.flatMap(j=>j[2]),span=41577/16
    const hour=allCalls.filter(c=>c[3]>=5040&&c[2]<=8640)
    assert.equal(hour.length,48);assert.deepEqual([...new Set(hour.map(c=>c[0]))].sort(),[0,1,2,3])
    for(const [view,at] of [[first,5040],[mid,5040+(3600-span)/2],[last,8640-span]]){
      const durations=allCalls.filter(c=>c[3]>=at&&c[2]<=at+span).map(c=>(c[3]-c[2])*rail.h/span).sort((a,b)=>a-b)
      const rendered=view.frame.bars.map(b=>b[3]).sort((a,b)=>a-b)
      assert.equal(rendered.length,durations.length)
      rendered.forEach((v,i)=>assert.ok(Math.abs(v-durations[i])<.02,JSON.stringify([v,durations[i]])))
      assert.ok(view.frame.words.includes(`${rendered.length} calls`))
      assert.equal(otherMark(view.frame)?.[3],0,'the selected hour has no unidentified calls, so its empty lane is hidden')
    }
    assert.notEqual(first.pixels,mid.pixels);assert.notEqual(mid.pixels,last.pixels)
    assert.equal(reverse.pixels,mid.pixels,'camera is reversible')
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth))
    const returned=await go(.999);assert.equal(returned.frame.links.length,747)
    const observed=returned.scroll-full.scroll
    assert.ok(observed>0&&observed<rail.h*5/.552*.65,'actual overview-to-return travel is shorter')
    assert.ok(Math.abs(observed-rail.extra*.999)<3,'camera returns within the measured scroll travel')
    await page.emulateMedia({reducedMotion:'reduce'});await expect(page.locator('.hole.night canvas')).toBeVisible()
    await expect(page.locator('.stage canvas')).not.toBeVisible()
  },authorFrames))

  test('The Spool graph keeps five measured and two supporting logo headers apart when a phone turns or zooms in', () => withPage({
    viewport: { width: 320, height: 568 }, deviceScaleFactor: 2, reducedMotion: 'reduce',
  }, async page => {
    const graph = page.locator('.hole.night'), canvas = graph.locator('canvas')
    await graph.scrollIntoViewIfNeeded()
    for (const [width, height] of [[320, 568], [568, 320], [430, 390], [260, 480], [480, 260], [390, 844]]) {
      await page.setViewportSize({ width, height })
      await expect.poll(() => canvas.evaluate(el => el.header?.width === el.clientWidth && el.header.marks.length)).toBe(7)
      const { marks, words, width: room, height: tall } = await canvas.evaluate(el => ({...el.header,height:el.clientHeight}))
      const supporting=marks.filter(m=>Math.abs(m.y-16)<.02)
      assert.equal(supporting.length,2,'two supporting title marks, not measured lanes')
      assert.equal(marks.length-supporting.length,5,'five measured logo lanes in the whole graph')
      assert.ok(await canvas.evaluate(el => el.clientHeight <= innerHeight), 'the whole graph fits on screen')
      assert.equal(words.filter(s=>['CC','AG','DV','GB','CU','IN','AN','GLM','?'].includes(s)).length,0)
      for (const [i,m] of marks.entries()) {
        assert.ok(m.x-m.r>=0&&m.x+m.r<=room&&m.y-m.r>=0&&m.y+m.r<=tall,`logo ${i} fits in ${room} by ${tall}px`)
        for(const n of marks.slice(0,i))assert.ok(Math.hypot(m.x-n.x,m.y-n.y)>=m.r+n.r-1,'logo headers do not overlap')
      }
    }
    const detail=page.locator('details[aria-label="Spool graph"]')
    await detail.locator('summary').press('Enter')
    await expect(detail.getByRole('link',{name:'Call evidence and lane names'})).toHaveAttribute('href','/docs/overnight#observed-local-work')
  }, `
    const proto=CanvasRenderingContext2D.prototype,{drawImage,arc,fillText,clearRect}=proto
    proto.clearRect=function(...a){this.canvas.header={width:this.canvas.width/this.getTransform().a,marks:[],words:[]};return clearRect.apply(this,a)}
    proto.drawImage=function(...a){const h=this.canvas.header,t=this.getTransform(),q=this.canvas.width/h?.width
      if(h&&a.length===9&&a[0] instanceof HTMLCanvasElement&&a[7]>8)h.marks.push({x:t.e/q,y:t.f/q,r:a[7]/2})
      return drawImage.apply(this,a)}
    proto.arc=function(x,y,r,...a){if(this.canvas.header&&r>6&&(x<50||y<70))this.canvas.header.marks.push({x,y,r});return arc.call(this,x,y,r,...a)}
    proto.fillText=function(word,...a){this.canvas.header?.words.push(String(word));return fillText.call(this,word,...a)}
  `))

  test('The night table stays under a finger as the graph loads', () => withPage({
    viewport: { width: 430, height: 390 }, hasTouch: true,
  }, async page => {
    const hole = page.locator('.hole.night'), table = page.locator('details[aria-label="Spool graph"]')
    const summary = table.locator('summary')
    let story
    await page.route('**/story.*.js', route => { story = route })
    // A reload would restore its own scroll position after the script runs.
    await page.goto('about:blank')
    await page.goto('/', { waitUntil: 'commit' })
    await expect.poll(() => Boolean(story)).toBe(true)
    await hole.scrollIntoViewIfNeeded()
    await expect.poll(() => hole.locator('img').evaluate(img => img.naturalWidth)).toBeGreaterThan(0)
    await summary.evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' }))
    const { x, y, width, height } = await summary.boundingBox()
    await story.fallback()
    await expect(hole.locator('canvas')).toBeVisible()
    await page.touchscreen.tap(x + width / 2, y + height / 2)
    await expect(table).toHaveAttribute('open', '')
  }))

  test('Without script, the night keeps its original picture and accessible evidence', () => withPage({
    viewport: { width: 320, height: 568 }, javaScriptEnabled: false,
  }, async page => {
    const hole = page.locator('.hole.night')
    await hole.scrollIntoViewIfNeeded()
    await expect.poll(() => hole.locator('img').evaluate(img => img.complete && img.naturalWidth > 0)).toBe(true)
    await expect(hole.locator('canvas')).toHaveCount(0)
    assert.ok(Math.abs((await hole.boundingBox()).height - 320 * .96) <= 1)
    await expect(page.locator('details[aria-label="Spool graph"] summary')).toHaveText('Evidence and earlier trace')
  }))

  test('Further down the page winds the thread', () => withPage(phone, async page => {
    const wound = () => page.locator('.turns').evaluate(el => Number(el.style.getPropertyValue('--wound')))
    const to = (name, edge) => page.evaluate(([name, edge]) => {
      const { top, bottom } = document.querySelector(name).getBoundingClientRect()
      scrollBy({ top: { top, bottom }[edge] - innerHeight / 2, behavior: 'instant' })
    }, [name, edge])
    assert.equal(await wound(), 0)
    await page.locator('#change summary').click()
    await expect(page.locator('#change details')).toHaveAttribute('open', '')
    await to('.turns', 'top')
    await expect.poll(wound).toBeGreaterThan(.05)
    assert.ok(await wound() < .6)
    await expect.poll(() => page.locator('.turns').evaluate(el => {
      const { top, height } = el.getBoundingClientRect()
      return Math.abs(Number(el.style.getPropertyValue('--wound')) - (innerHeight * .7 - top) / height)
    })).toBeLessThan(.01)
    await to('.turns', 'bottom')
    await expect.poll(wound).toBe(1)
  }))

  test('A phone loads little before anybody scrolls', async () => {
    const context = await browser.newContext({ baseURL: 'https://spool.ashlr.ai', ...phone }), files = []
    await context.route('**', route => {
      const { pathname } = new URL(route.request().url()), name = pathname === '/' ? 'index.html' : pathname.slice(1)
      files.push(name)
      return route.fulfill({ path: join(out, name) })
    })
    const page = await context.newPage()
    await page.goto('/', { waitUntil: 'networkidle' })
    await expect(page.locator('.stage canvas')).toHaveCount(1)
    await expect(page.locator('.words .hole canvas')).toHaveCount(0)
    await expect(page.locator('.story > .step .hole canvas')).toHaveCount(1)
    await context.close()
    const size = names => names.reduce((sum, name) => sum + gzipSync(readFileSync(join(out, name))).length, 0) / 1000
    const story = files.findIndex(name => name.startsWith('story.')), loaded = files.filter(name => name !== 'text.woff2') // The tests' own.
    assert.ok(story > 0 && !files.slice(0, story).includes('logos.svg') && !files.slice(0, story).includes('story-logos.67746f1c.webp'), files.join())
    assert.ok(!loaded.includes('logos.svg'), 'load individual marks, not the entire vector sheet')
    assert.ok(!loaded.some(name=>/^images\/loop(?:-dark)?\.webp$/.test(name)), 'the static loop is only for scriptless readers')
    assert.ok(!loaded.some(name => name.startsWith('images/workshop/')), loaded.join())
    assert.ok(!loaded.some(name => name.startsWith('images/workspaces/')), loaded.join())
    assert.ok(!loaded.some(name => /^(phone-preview\.|images\/phone)/.test(name)), loaded.join())
    assert.ok(size(loaded) < 170, `${size(loaded)} KB: ${loaded.join(', ')}`)
  })

  test('The open night table keeps its commit links above the next picture', () => withPage({
    viewport: { width: 320, height: 568 }, javaScriptEnabled: false,
  }, async page => {
    const night = page.locator('details[aria-label="Spool graph"]')
    const summary = night.locator('summary')
    await summary.scrollIntoViewIfNeeded()
    await summary.press('Enter')
    const link=night.locator('tbody a').nth(1)
    await link.scrollIntoViewIfNeeded()
    assert.ok(await link.evaluate(link => {
      const { x, y, width, height } = link.getClientRects()[0]
      return link.contains(document.elementFromPoint(x + width / 2, y + height / 2))
    }), 'the next picture must not cover a commit link')
  }))

  test('The night opens as a table over the page', () => withPage({ viewport: { width: 390, height: 780 } }, async page => {
    const night = page.locator('details', { hasText: 'Evidence and earlier trace' })
    await expect(page.locator('.stage canvas')).toHaveCount(1)
    await expect(page.locator('.words .hole canvas')).toHaveCount(0)
    await night.locator('summary').scrollIntoViewIfNeeded()
    const before = await page.evaluate(() => scrollY)
    for (const close of [() => night.getByText('Evidence and earlier trace').click(), () => page.mouse.click(195, 60)]) {
      await night.locator('summary').click()
      const { y, height } = await night.boundingBox()
      assert.ok(Math.abs(y - 156) < 2 && Math.abs(y + height - 780) < 2, `the table is at ${y} and ${height} high`)
      await expect(night.locator('tbody tr').first()).toBeInViewport()
      await page.mouse.move(195, 60)
      await page.mouse.wheel(0, 600)
      await page.waitForTimeout(200)
      assert.equal(await page.evaluate(() => scrollY), before)
      await close()
      await expect(night).not.toHaveAttribute('open')
    }
  }))

  for (const width of [320, 1024]) test(`Pricing terms open and close from the edge of the shaded row at ${width}px`, () => withPage({
    viewport: { width, height: 800 }, hasTouch: width === 320, isMobile: width === 320, javaScriptEnabled: false, reducedMotion: 'reduce',
  }, async page => {
    await page.goto('/pricing')
    const terms = page.locator('main details')
    const row = await terms.boundingBox()
    const toggle = position => width === 320 ? terms.tap({ position }) : terms.click({ position })
    await toggle({ x: 8, y: 8 })
    await expect(terms).toHaveAttribute('open')
    await toggle({ x: row.width - 8, y: row.height - 8 })
    await expect(terms).not.toHaveAttribute('open')
  }))

  for (const [width, jump] of [[320, 'usage rates'], [1440, 'Cloud plans']]) test(`Pricing leads back to the download and both inquiries at ${width}px`, () => withPage({
    viewport: { width, height: 800 }, javaScriptEnabled: width !== 320, reducedMotion: 'reduce',
  }, async page => {
    const tab = browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab'
    await page.goto('/pricing')
    await page.getByRole('link', { name: jump }).press('Enter')
    await expect(page.locator('main h2:target')).toBeInViewport()
    await page.locator('main summary').press('Enter')
    await page.keyboard.press(tab)
    const back = page.locator(':focus')
    await expect(back).toHaveAccessibleName('Back to download and contact options')
    const box = await back.boundingBox()
    assert.ok(box.height >= 44 && box.x >= 0 && box.x + box.width <= width)
    await page.keyboard.press('Enter')
    const choices = page.getByRole('group', { name: 'Download and contact options' })
    await expect(choices).toBeFocused()
    await expect(choices).toBeInViewport()
    for (const href of ['/#get', '/contact?topic=spool-cloud', '/contact']) {
      await page.keyboard.press(tab)
      await expect(choices.locator(`a[href="${href}"]`)).toBeFocused()
    }
  }))

  for (const [width, colorScheme] of [[320, 'light'], [1280, 'dark']]) for (const beta of [false, true]) test(`Enterprise inquiry requests a stored receipt at ${width}px in ${colorScheme}, ${beta ? 'private beta' : 'general contact'}`, () => withPage({ viewport: { width, height: 844 }, colorScheme, canonicalContact: true }, async page => {
    if (beta) await page.goto('/contact?topic=spool-cloud')
    const section = page.locator('#contact'), form = section.locator('form')
    const email = form.getByLabel('Your email (required)'), name = form.getByLabel('Your name (optional)')
    const team = form.getByLabel('Team or organization (optional)'), inquiry = form.getByLabel('What would you like to discuss? (required)')
    const send = form.getByRole('button', { name: 'Send inquiry' }), status = section.getByRole('status')
    await section.scrollIntoViewIfNeeded()
    await expect(form).toBeVisible()
    await expect(section.getByRole('heading', { level: 1 })).toHaveText(beta ? 'Spool Cloud private beta' : 'Contact the Spool team')
    await expect(inquiry).toHaveValue(beta ? 'I’m interested in the Spool Cloud private beta. I’d like to run: ' : '')
    await expect(email).toHaveValue('')
    assert.deepEqual(await page.evaluate(() => window.contactCalls), [])
    await expect(section.getByRole('link', { name: 'support@ashlr.ai' })).toHaveAttribute('href', 'mailto:support@ashlr.ai')
    await send.click()
    assert.equal(await email.evaluate(el => el.validity.valueMissing), true)
    await email.fill('example@example.invalid')
    await inquiry.fill('   ')
    await send.click()
    assert.equal(await inquiry.evaluate(el => el.validity.customError), true)
    assert.deepEqual(await page.evaluate(() => window.contactCalls), [])
    const requests = []
    page.on('request', request => requests.push(request.method()))
    await name.fill('Synthetic Name')
    await team.fill('Synthetic & Example +?')
    const text = beta ? 'I’m interested in the Spool Cloud private beta. I’d like to run: synthetic factory' : 'Line 1 & ? # %\nLine 2 café'
    await inquiry.fill(text)
    await send.focus()
    await expect(send).toBeFocused()
    await send.press('Space')
    await expect(status).toContainText('Sending')
    await expect(form.getByRole('button', { name: 'Sending…' })).toBeDisabled()
    await expect(email).toBeDisabled()
    await form.evaluate(el => el.dispatchEvent(new Event('submit', { cancelable: true })))
    assert.equal((await page.evaluate(() => window.contactCalls)).length, 1)
    const [first] = await page.evaluate(() => window.contactCalls)
    assert.equal(first.url, '/api/contact')
    assert.equal(first.method, 'POST')
    assert.deepEqual(Object.keys(first.body).sort(), ['email','idempotencyKey','message','name','team','website'])
    assert.equal(first.body.email, 'example@example.invalid')
    assert.equal(first.body.message, text)
    assert.equal(first.body.website, '')
    assert.match(first.body.idempotencyKey, /^[0-9a-f-]{36}$/)
    await page.evaluate(() => window.contactRespond({ success: true, stored: false }))
    await expect(status).toContainText('Receipt could not be confirmed')
    await expect(inquiry).toHaveValue(first.body.message)
    await send.click()
    await expect(status).toContainText('Sending')
    assert.equal((await page.evaluate(() => window.contactCalls))[1].body.idempotencyKey, first.body.idempotencyKey)
    await page.evaluate(() => window.contactReject())
    await expect(status).toContainText('Receipt could not be confirmed')
    await expect(email).toHaveValue(first.body.email)
    await inquiry.fill('Changed inquiry')
    await send.click()
    await expect(status).toContainText('Sending')
    const last = (await page.evaluate(() => window.contactCalls))[2]
    assert.notEqual(last.body.idempotencyKey, first.body.idempotencyKey)
    await page.evaluate(() => window.contactRespond({ success: true, stored: true, submissionId: 'CNT-1234ABCD', notified: false, replayed: false }))
    await expect(status).toContainText('Reference: CNT-1234ABCD')
    await expect(status).toContainText('Email notification could not be confirmed')
    await expect(inquiry).toHaveValue('')
    await expect(email).toHaveValue('')
    await expect(send).toBeEnabled()
    assert.ok(requests.every(method => method === 'GET'), 'mocked contact fetch never reaches the network')
    for (const field of [email, name, team, inquiry, send]) assert.ok((await field.boundingBox()).height >= 44)
    assert.ok(await section.evaluate(el => el.scrollWidth <= el.clientWidth + 1))
  }, `window.contactCalls = []; const realFetch = window.fetch;
    window.fetch = (url, options) => {
      if (url !== '/api/contact') return realFetch(url, options);
      window.contactCalls.push({url, method:options.method, body:JSON.parse(options.body)});
      return new Promise((resolve, reject) => {
        window.contactRespond = body => resolve({ok:true,status:body.replayed ? 200 : 201,json:async()=>body});
        window.contactReject = () => reject(new Error('synthetic offline'));
      });
    }`))

  test('Only the exact Spool Cloud topic changes the contact form', () => withPage({ canonicalContact: true }, async page => {
    for (const query of ['', '?topic=other', '?topic=spool-cloud&topic=other', '?topic=%3Cscript%3E', '?topic=SPOOL-CLOUD']) {
      await page.goto('/contact' + query)
      await expect(page.getByRole('heading', { level: 1 })).toHaveText('Contact the Spool team')
      await expect(page.getByLabel('What would you like to discuss? (required)')).toHaveValue('')
    }
  }))

  test('Account sign-in is a GitHub link without JavaScript', () => withPage({ javaScriptEnabled: false }, async page => {
    await page.goto('/account')
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Account')
    await expect(page.getByRole('link', { name: 'Sign in with GitHub' })).toHaveAttribute('href', '/api/auth/github')
    await page.goto('/account/device')
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Allow the command line')
  }))

  test('Whoever has a plan manages it, and is offered no second one', () => withPage({ canonicalContact: true, bypassCSP: true }, async page => {
    const plan = { id: 'pro', name: 'Pro', status: 'past_due', subscribed: true }
    await page.route('**/api/account', route => route.fulfill({ json: {
      user: { login: 'someone' }, csrf: 'c', plan, factories: [],
      plans: [{ id: 'local', name: 'Local', paid: false }, { id: 'pro', name: 'Pro', paid: true }, { id: 'team', name: 'Team', paid: true }],
    } }))
    await page.route('**/api/cloud/resources', route => route.fulfill({ json: { resources: [{ id: 'one', name: 'Work computer' }] } }))
    await page.goto('/account')
    const buttons = page.locator('#account-upgrade').getByRole('button')
    await expect(buttons).toHaveText(['Manage billing'])
    await expect(page.locator('#account-connections').getByRole('button')).toHaveText(['Take back'])
    Object.assign(plan, { id: 'local', name: 'Local', status: 'canceled', subscribed: false })
    await page.reload()
    await expect(buttons).toHaveText(['Upgrade to Pro', 'Upgrade to Team'])
  }))

  test('A customer sets what a month may cost from the keyboard', () => withPage({ canonicalContact: true, bypassCSP: true }, async page => {
    const asked = []
    await page.route('**/api/account', route => route.fulfill({ json: {
      user: { login: 'someone' }, csrf: 'c', plan: { id: 'pro', name: 'Pro', status: 'active', subscribed: true }, factories: [],
      plans: [{ id: 'pro', name: 'Pro', paid: true, hosted_factory: true }],
    } }))
    await page.route('**/api/cloud/resources', route => route.fulfill({ json: { resources: [] } }))
    const meter = { used: 1, included: 2, overage_cents: 0 }
    await page.route(/\/api\/billing\/usage/, route => route.fulfill({ json: {
      meters: { hosted_factory_hour: meter, agent_run: meter, compute_minute: meter }, invoice_preview: { total_cents: 2900 }, projection: null,
      spend_cap: { cap_cents: asked.length ? 2000 : 10_000, remaining_cents: 2000, state: 'ok' },
    } }))
    await page.route('**/api/billing/cap', route => {
      asked.push(route.request().postDataJSON())
      return route.fulfill({ json: { ok: true } })
    })
    await page.goto('/account')
    const field = page.getByLabel('What a month may cost on top of the plan, in dollars')
    await expect(field).toHaveValue('100')
    await field.fill('20')
    await field.press('Enter')
    await expect(page.locator('#account-status')).toHaveText(/^From \$20 on top of your plan/)
    await expect(field).toHaveValue('20')
    assert.deepEqual(asked, [{ cap_usd: 20, csrf: 'c' }])
  }))

  test('Whoever is signed in can allow a computer', () => withPage({ canonicalContact: true, bypassCSP: true }, async page => {
    const asked = []
    await page.route('**/api/account', route => route.fulfill({ json: {
      user: { login: 'someone' }, csrf: 'c', plan: { id: 'local', name: 'Local', status: 'active' }, factories: [], plans: [],
    } }))
    await page.route('**/api/cloud/device/confirm', route => {
      asked.push(route.request().postDataJSON())
      return route.fulfill({ json: { ok: true } })
    })
    await page.goto('/cloud/device')
    await expect(page.locator('#device-form')).toBeVisible()
    await expect(page.locator('#device-signin')).toBeHidden()
    await page.locator('#device-code').fill('a1b2c3d4')
    await page.getByRole('button', { name: 'Approve' }).click()
    await expect(page.locator('#account-status')).toHaveText('The command line can finish signing in.')
    assert.deepEqual(asked, [{ user_code: 'a1b2c3d4' }])
  }))

  test('Enterprise contact has a direct link without JavaScript', () => withPage({ ...phone, javaScriptEnabled: false }, async page => {
    const section = page.locator('#contact')
    await expect(section.locator('form')).toHaveCount(0)
    await expect(section.getByRole('link', { name: 'Send an inquiry' })).toHaveAttribute('href', '/contact')
    await expect(section.getByRole('link', { name: 'support@ashlr.ai' })).toBeVisible()
    await expect(section.getByRole('link', { name: 'support@ashlr.ai' })).toHaveAttribute('href', 'mailto:support@ashlr.ai')
    await expect(page.getByRole('link', { name: 'Enterprise contact' })).toHaveAttribute('href', '/contact')
    await section.getByRole('link', { name: 'Send an inquiry' }).click()
    await expect(page).toHaveURL(/\/contact$/)
    await expect(section.locator('form')).toBeHidden()
    await expect(section.getByRole('link', { name: 'support@ashlr.ai' })).toHaveAttribute('href', 'mailto:support@ashlr.ai')
  }))

  for (const [width, colorScheme] of [[320, 'light'], [1280, 'dark']]) test(`Game development guide is readable from the homepage at ${width}px in ${colorScheme}`, () => withPage({ viewport: { width, height: 844 }, colorScheme, reducedMotion: 'reduce', javaScriptEnabled: false }, async page => {
    const section = page.locator('#audiences')
    await expect(section.getByRole('heading', { name: 'Who Spool is for' })).toBeVisible()
    await expect(section.getByRole('listitem')).toHaveCount(6)
    for (const name of ['AI researchers', 'Agentic engineers', 'Forward-deployed engineering teams', 'Enterprise and GovCon teams', 'Independent builders', 'Products and games']) {
      await expect(section.getByRole('heading', { name, exact: true })).toBeVisible()
    }
    const flywheel = page.getByRole('region', { name: 'The engineering flywheel' })
    await expect(flywheel.getByRole('link', { name: 'Measure verified outcomes and repeat.' })).toHaveAttribute('href', '/docs/design#is-it-getting-better')
    assert.ok(await flywheel.evaluate(el => el.scrollWidth <= el.clientWidth + 1))
    assert.ok(await section.evaluate(el => el.previousElementSibling.classList.contains('help') && el.nextElementSibling.id === 'contact'))
    const guide = section.locator('#game-development').getByRole('link', { name: 'game development' })
    await guide.scrollIntoViewIfNeeded()
    const box = await guide.boundingBox()
    assert.ok(box && box.height >= 44 && box.x >= 0 && box.x + box.width <= width, 'the guide link fits a tap target')
    assert.ok(await section.evaluate(el => el.scrollWidth <= el.clientWidth + 1))
    await guide.focus()
    await expect(guide).toBeFocused()
    await page.keyboard.press('Enter')
    await expect(page).toHaveURL(/\/docs\/game-development$/)
    await expect(page.getByRole('heading', { level: 1, name: 'A software factory for game development' })).toBeVisible()
    await expect(page.getByText('Spool does not include a game engine or an engine-specific adapter.', { exact: false })).toBeVisible()
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1))
  }))

  for (const [width, colorScheme] of [[320, 'light'], [393, 'dark'], [1440, 'light']]) test(`The engineering flywheel is one readable sequence at ${width}px`, () => withPage({ viewport: { width, height: 844 }, colorScheme, reducedMotion: 'reduce', javaScriptEnabled: false }, async page => {
    const flywheel = page.getByRole('region', { name: 'The engineering flywheel' })
    await expect(flywheel.getByRole('heading', { name: 'The engineering flywheel' })).toBeVisible()
    await expect(flywheel.getByRole('listitem')).toHaveCount(5)
    assert.deepEqual(await flywheel.getByRole('list').getByRole('heading').allTextContents(), ['Question', 'Delete', 'Simplify', 'Accelerate', 'Automate'])
    const layout = await flywheel.evaluate(el => {
      const box = node => node.getBoundingClientRect(), heading = box(el.querySelector('h2')), cards = [...el.querySelectorAll('li')].map(box)
      return { top: heading.top - box(el.previousElementSibling).bottom, next: box(el.nextElementSibling.querySelector('h2')).top - box(el).bottom,
        fits: el.scrollWidth <= el.clientWidth + 1 && [...el.querySelectorAll('h3, p, a')].every(node => node.scrollWidth <= node.clientWidth + 1 || getComputedStyle(node).display === 'inline'),
        before: el.previousElementSibling.id, after: el.nextElementSibling.id === 'tools',
        cards: cards.map(({ x, y, right, bottom }) => ({ x, y, right, bottom })) }
    })
    assert.ok(layout.before === 'capabilities' && layout.after && layout.fits, JSON.stringify(layout))
    assert.ok(layout.top >= 48 && layout.next >= 52 && layout.next <= 88, JSON.stringify(layout))
    for (let i = 1; i < layout.cards.length; i++) {
      const previous = layout.cards[i-1], card = layout.cards[i]
      assert.ok(width < 1000 ? card.y >= previous.bottom && card.x === previous.x : card.x >= previous.right && card.y === previous.y)
    }
    const link = flywheel.getByRole('link', { name: 'Measure verified outcomes and repeat.' })
    await expect(link).toHaveAttribute('href', '/docs/design#is-it-getting-better')
    await expect(flywheel.getByText('Judge progress by verified results per hour, not calls.')).toBeVisible()
    await link.focus()
    await expect(link).toBeFocused()
    const mark = flywheel.locator('.flywheel-repeat svg')
    await expect(mark).toHaveAttribute('aria-hidden', 'true')
    assert.equal(await mark.evaluate(el => getComputedStyle(el).transform), 'none')
    assert.equal(await mark.evaluate(el => getComputedStyle(el).transitionDuration), '0s')
    if (width < 1000) assert.ok((await link.boundingBox()).height >= 44)
    if (width === 320) {
      await page.keyboard.press('Enter')
      await expect(page).toHaveURL(/\/docs\/design#is-it-getting-better$/)
      await expect(page.getByRole('heading', { name: 'Is it getting better?' })).toBeVisible()
    }
  }))

  test('On a phone there is room for a finger', () => withPage({ viewport: { width: 390, height: 780 } }, async page => {
    for (const thing of await page.locator('nav a, .actions a, summary, .views label, .systems label, .files a, .copy .button').all()) {
      if (await thing.isVisible()) assert.ok((await thing.boundingBox()).height >= 44, `${await thing.textContent()} is too low`)
    }
    await page.goto('/docs')
    for (const thing of await page.locator('dt a, .pages a:visible').all()) {
      assert.ok((await thing.boundingBox()).height >= 44, `${await thing.textContent()} is too low`)
    }
  }))

  test('A phone can jump to a guide section by keyboard without scripts', () => withPage({
    viewport: { width: 320, height: 640 }, javaScriptEnabled: false,
  }, async page => {
    const tab = browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab'
    await page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: 'Docs' }).press('Enter')
    await page.locator('article a[href="/docs/start"]').press('Enter')
    await page.getByRole('link', { name: 'Skip to content' }).press('Enter')
    await page.keyboard.press(tab)
    const summary = page.locator('article summary', { hasText: 'On this page' })
    await expect(summary).toBeFocused()
    await page.keyboard.press('Enter')
    const headings = await page.locator('article h2').allTextContents()
    const links = page.locator('article details a')
    await expect(links).toHaveText(headings)
    for (const link of await links.all()) {
      await page.keyboard.press(tab)
      await expect(link).toBeFocused()
      const box = await link.boundingBox()
      assert.ok(box.height >= 44 && box.x >= 0 && box.x + box.width <= 320)
    }
    await page.keyboard.press('Enter')
    await expect(page.locator('article h2:target')).toHaveText(headings.at(-1))
    await expect(page.locator('article h2:target')).toBeInViewport()
    await page.setViewportSize({ width: 901, height: 640 })
    await expect(summary).toBeHidden()
    await expect(page.locator('.pages li li a:visible')).toHaveText(headings)
  }))

  test('On a phone a page ends with its own subject, and a table that a program printed stays one', () => withPage({ viewport: { width: 390, height: 780 } }, async page => {
    await page.goto('/docs')
    await expect(page.locator('.pages a:visible')).toHaveText(['All pages', 'For agents', 'Changelog'])
    await page.goto('/docs/usage')
    await expect(page.locator('.pages p:visible')).toHaveCount(1)
    await expect(page.locator('.pages p:visible + ul [aria-current]')).toBeVisible()
    const [wraps, lines] = await page.locator('.code code').first().evaluate(code => {
      const line = parseFloat(getComputedStyle(code).lineHeight)
      return [Math.round(code.getBoundingClientRect().height / line), code.textContent.trimEnd().split('\n').length]
    })
    assert.equal(wraps, lines)
    // A command wraps between its words, not inside an option.
    for (const word of await page.locator('.copy code span').filter({ hasText: /^--/ }).all()) {
      assert.ok((await word.boundingBox()).height < 30, `${await word.textContent()} is broken in two`)
    }
  }))

  test('A phone hands the sentence for an agent to another app', () => withPage({ hasTouch: true }, async page => {
    await expect(page.locator('#get [data-send] code')).toHaveText('Set up Spool for this project. Follow https://spoolsf.com/llms.txt')
    for (const box of await page.locator('.copy').filter({ has: page.getByRole('button', { name: 'Send' }) }).all()) {
      await box.getByRole('button', { name: 'Send' }).click()
      assert.equal(await page.evaluate(() => window.shared), await box.locator('code').textContent())
    }
    await expect(page.getByRole('button', { name: 'Send' })).toHaveCount(2)
  }, `Object.defineProperties(navigator, {
    share: {value: async ({ text }) => { window.shared = text }}, maxTouchPoints: {value: 5}})`))

  test('The thread of the numbers has its words in the window and says each moment', () => withPage({ reducedMotion: 'reduce' }, async page => {
    await page.goto('/numbers')
    await expect(page.locator('.numbers .hero').first().locator('p').first()).toContainText('made from the count of January 3, 2028 at 00:00 UTC')
    for (const width of [320, 390, 768, 1440]) {
      await page.setViewportSize({ width, height: 900 })
      for (const word of await page.locator('.curve').first().locator('.label, time').all()) {
        const box = await word.boundingBox()
        assert.ok(box.x >= 0 && box.x + box.width <= width && box.height < 30, `${await word.textContent()} at ${width}: ${JSON.stringify(box)}`)
      }
    }
    const curve = page.locator('.curve > svg').first(), told = curve.locator('.at text')
    const { width, height } = await curve.boundingBox()
    assert.equal(await curve.locator('.at').nth(52).evaluate(el => getComputedStyle(el).opacity), '0')
    await curve.hover({ position: { x: width / 2, y: height / 2 } })
    assert.equal(await curve.locator('.at').nth(52).evaluate(el => getComputedStyle(el).opacity), '1')
    await expect(told.nth(52)).toHaveText('Jan 4, 2027: 44,200 of 46,800 verified')
  }))

  test('Public landing pace changes the interval without inventing landings', () => withPage({ ...phone, reducedMotion: 'reduce' }, async page => {
    await page.goto('/numbers')
    const panel = page.locator('[data-pace-panel]'), period = panel.getByLabel('Period', { exact: true }), interval = panel.getByLabel('Interval', { exact: true })
    await expect(period).toBeVisible()
    await expect(panel.locator('.pace-summary strong').first()).toHaveText('900')
    await expect(panel.locator('.pace-summary strong').nth(1)).toHaveText('850')
    await expect(panel.locator('[data-pace-index]')).toHaveCount(48)
    await interval.selectOption('900')
    await expect(panel.locator('.pace-summary strong').first()).toHaveText('900')
    await expect(panel.locator('[data-pace-index]')).toHaveCount(95)
    await period.selectOption('1')
    await expect(panel.locator('.pace-summary strong').first()).toHaveText('900')
    await expect(panel.locator('[data-pace-index]')).toHaveCount(671)
    await period.selectOption('3')
    await expect(interval).toHaveValue('604800')
    await expect(panel.locator('.pace-resolution')).toBeVisible()
    await expect(panel.locator('.pace-summary strong').first()).toHaveText('93,600')
    await expect(panel.locator('.pace-summary strong').nth(1)).toHaveText('88,400')
    await expect(panel.locator('.pace-table summary')).toBeVisible()
    await panel.locator('.pace-table summary').click()
    await expect(panel.getByRole('columnheader', {name: 'Verified'})).toBeVisible()
    for (const width of [320,390,768,1440]) {
      await page.setViewportSize({width,height:900})
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth <= innerWidth+1), 'page overflows at '+width)
      for (const select of [period, interval]) assert.ok((await select.boundingBox()).height >= 44)
    }
  }))

  test('Public landing pace keeps its default chart without JavaScript', () => withPage({ ...phone, javaScriptEnabled: false }, async page => {
    await page.goto('/numbers')
    const panel = page.locator('[data-pace-panel]')
    await expect(panel.locator('.pace-controls')).toBeHidden()
    await expect(panel.locator('.pace-summary strong').first()).toHaveText('900')
    await expect(panel.locator('[data-pace-index]')).toHaveCount(48)
  }))

  test('One click copies a line, and the button says so', () => withPage({}, async page => {
    for (const path of ['/', '/docs/start']) {
      await page.goto(path)
      for (const box of await page.locator('.copy:visible').all()) {
        await box.getByRole('button', { name: 'Copy' }).click()
        await expect(box.getByRole('button')).toHaveText('Copied')
        assert.equal(await page.evaluate(() => window.copied), await box.locator('code').textContent())
      }
    }
  }, `Object.defineProperty(navigator, 'clipboard', {value: {writeText: async text => { window.copied = text }}})`))

  for (const width of [320, 1280]) test(`Copy unavailable keeps text and explains the recovery at ${width}px`, () => withPage({viewport:{width,height:844}}, async page => {
    const path=width===320?'/':'/docs/start'
    await page.goto(path)
    const box=page.locator('.copy:visible').first(), button=box.getByRole('button',{name:'Copy'}), code=box.locator('code')
    const text=await code.textContent()
    await button.focus()
    await page.keyboard.press('Enter')
    await expect(box.getByRole('status')).toHaveText('Copy unavailable. Select and copy the text.')
    await expect(button).toBeFocused()
    await expect(button).toHaveText('Copy')
    assert.equal(await code.textContent(),text)
    assert.notEqual(await code.evaluate(el=>getComputedStyle(el).userSelect),'none')
    const status=await box.getByRole('status').boundingBox(), bounds=await box.boundingBox()
    assert.ok(status && bounds && status.x>=bounds.x && status.x+status.width<=bounds.x+bounds.width+1)
    await page.evaluate(()=>{window.copyBlocked=false})
    await page.keyboard.press('Enter')
    await expect(box.getByRole('button')).toHaveText('Copied')
    await expect(box.getByRole('status')).toBeEmpty()
    assert.equal(await page.evaluate(()=>window.copied),text)
  }, `window.copyBlocked=true; Object.defineProperty(navigator,'clipboard',{value:{
    writeText: async text=>{if(window.copyBlocked) throw new DOMException('Denied','NotAllowedError'); window.copied=text}
  }})`))

  test('Copy unavailable when no clipboard API is exposed', () => withPage({}, async page => {
    const box=page.locator('.copy:visible').first()
    await box.getByRole('button',{name:'Copy'}).click()
    await expect(box.getByRole('status')).toHaveText('Copy unavailable. Select and copy the text.')
    await expect(box.locator('code')).not.toBeEmpty()
  }, `Object.defineProperty(navigator,'clipboard',{value:undefined})`))

  test('The manual agent link tells a newcomer it is for unlisted agents', () => withPage({
    viewport: { width: 320, height: 844 }, javaScriptEnabled: false,
  }, async page => {
    const link = page.getByRole('link', { name: 'connect an unlisted agent manually', exact: true })
    await expect(link).toHaveAttribute('href', '/docs/providers#connect-one-by-hand')
    await link.click()
    await expect(page).toHaveURL(/\/docs\/providers#connect-one-by-hand$/)
    await expect(page.getByRole('heading', { name: 'Connect one by hand', exact: true })).toBeVisible()
  }))

  for (const [width, colorScheme] of [[320, 'light'], [390, 'dark'], [1440, 'light']]) test(`Workspace links share one grid at ${width}px without scripts`, () => withPage({
    viewport: { width, height: 844 }, colorScheme, javaScriptEnabled: false, hasTouch: width < 500,
  }, async page => {
    const group = page.getByRole('list', { name: 'Apps for many agents' })
    const recognized = JSON.parse(readFileSync(at('../adapters/workbenches.json')))
    const examples = JSON.parse(readFileSync(at('workspace-examples.json')))
    const plain = readFileSync(join(out, 'llms.txt'), 'utf8')
    await expect(group.getByRole('link')).toHaveCount(recognized.length + examples.length)
    await expect(page.getByRole('list', { name: 'More agent tools' })).toHaveCount(0)
    for (const { name, folder, mark } of recognized) {
      const link = group.getByRole('link', { name, exact: true })
      await expect(link).toHaveAccessibleDescription(`Recognized workspace folder: ${folder}. Choose a project and connect a coding agent.`)
      await expect(link).toHaveAttribute('href', '/docs/apps-many-agents#recognized-workspaces')
      await expect(link.locator('img')).toHaveAttribute('src', '/marks/' + mark + '.svg')
      assert.ok(plain.includes(`- ${name}: Recognized workspace.`), name)
    }
    for (const { name, how, page: target, file } of examples) {
      const link = group.getByRole('link', { name, exact: true })
      await expect(link).toHaveAccessibleDescription(how)
      await expect(link).toHaveAttribute('href', '/' + target.replace('.md', ''))
      await expect(link.locator('img')).toHaveAttribute('src', '/images/workspaces/' + file)
      assert.ok(plain.includes(`- ${name}: Independent tool.`), name)
    }
    for (const link of await group.getByRole('link').all()) {
      await expect(link.locator('.work-tip')).toBeHidden()
      const box = await link.boundingBox()
      assert.ok(box.height >= 44 && box.width >= 44 && box.x >= 0 && box.x + box.width <= width, await link.textContent())
      assert.ok(await link.evaluate(a => a.scrollWidth <= a.clientWidth + 1), await link.textContent())
      await expect(link.locator('img')).toHaveAttribute('loading', 'lazy')
    }
    const columns = await group.locator('a').evaluateAll(links => new Set(links.map(a => Math.round(a.getBoundingClientRect().left))).size)
    assert.equal(columns, width < 500 ? 2 : 4)
    await group.getByRole('link', { name: recognized.at(-1).name, exact: true }).focus()
    await page.keyboard.press(browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab')
    await expect(group.getByRole('link', { name: examples[0].name, exact: true })).toBeFocused()
    await group.getByRole('link', { name: 'Jean' }).click()
    await expect(page).toHaveURL(/\/docs\/apps-many-agents#jean$/)
    await expect(page.locator('#jean')).toBeInViewport()
    await expect(page.getByText('Spool does not manage their sessions', { exact: false })).toBeVisible()
  }))

  for (const [width,colorScheme] of [[320,'light'],[390,'dark'],[1440,'light']]) test(`Documented agents share the coding gallery at ${width}px`,()=>withPage({viewport:{width,height:844},colorScheme,reducedMotion:'reduce',javaScriptEnabled:false},async page=>{
    const group=page.getByRole('list',{name:'Coding agents'}), links=group.locator('a[href="/docs/providers#tools-outside-the-catalog"]')
    await expect(group.getByRole('link')).toHaveCount(50)
    await expect(page.getByRole('heading',{name:'Bring your own agents'})).toHaveCount(0)
    const names=['Ante','Autohand Code','Codebuff','Command Code','DeepSeek Harness','Freebuff','MiMo Code','MiniMax Code','oh-my-pi','OpenClaude','Prime Agent','Reasonix','Rovo Dev','TRAE CN','ZCode']
    await expect(links).toHaveCount(names.length)
    for(const name of names){
      const link=group.getByRole('link',{name,exact:true})
      await expect(link).toHaveAttribute('href','/docs/providers#tools-outside-the-catalog')
      await expect(link.locator('img')).toHaveAttribute('alt','')
      await link.scrollIntoViewIfNeeded()
      await expect.poll(()=>link.locator('img').evaluate(img=>img.naturalWidth)).toBeGreaterThan(0)
      const box=await link.boundingBox()
      assert.ok(box.height>=44&&box.width>=44&&box.x>=0&&box.x+box.width<=width+1,name)
      assert.ok(await link.evaluate(a=>a.scrollWidth<=a.clientWidth+1),name)
    }
    assert.equal(await links.evaluateAll(rows=>new Set(rows.map(a=>Math.round(a.getBoundingClientRect().left))).size),width<500?2:4)
    await links.first().focus()
    await page.keyboard.press(browser.browserType().name()==='webkit'?'Alt+Tab':'Tab')
    await expect(links.nth(1)).toBeFocused()
    await links.last().click()
    await expect(page).toHaveURL(/\/docs\/providers#tools-outside-the-catalog$/)
    await page.waitForLoadState('load')
    await expect(page.getByRole('heading',{name:'Tools outside the catalog'})).toBeInViewport()
  }))
  test('Unlisted guide navigation reaches its heading with default motion',()=>withPage({viewport:{width:390,height:844},javaScriptEnabled:false,reducedMotion:'no-preference'},async page=>{
    assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).scrollBehavior),'smooth')
    await page.getByRole('list',{name:'Coding agents'}).getByRole('link',{name:'ZCode',exact:true}).click()
    await expect(page).toHaveURL(/\/docs\/providers#tools-outside-the-catalog$/)
    await page.waitForLoadState('load')
    assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).scrollBehavior),'auto')
    await expect.poll(()=>page.evaluate(()=>{
      const target=document.getElementById('tools-outside-the-catalog'),r=target?.getBoundingClientRect()
      return !!r&&r.top>=0&&r.bottom<=innerHeight
    })).toBe(true)
  }))
  for (const reducedMotion of ['no-preference','reduce']) test(`Unlisted marks enter once with ${reducedMotion} motion`,()=>withPage({viewport:{width:390,height:844},reducedMotion},async page=>{
    const badges=page.locator('.coding a[href="/docs/providers#tools-outside-the-catalog"] img'),first=badges.first()
    const show=()=>first.evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}))
    await show();await expect(first).toBeInViewport()
    const count=await badges.count(), starts=()=>page.evaluate(()=>window.badgeStarts)
    await badges.last().evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}))
    if(reducedMotion==='reduce')assert.equal(await starts(),0)
    else await expect.poll(starts).toBe(count)
    await page.evaluate(()=>scrollTo({top:0,behavior:'instant'}));await show();await page.waitForTimeout(800)
    assert.equal(await starts(),reducedMotion==='reduce'?0:count)
    await expect(first).toHaveCSS('opacity','1')
    await page.emulateMedia({reducedMotion:'reduce'})
    await expect.poll(()=>badges.evaluateAll(rows=>rows.every(el=>!el.getAnimations().length))).toBe(true)
  },`window.badgeStarts=0;const animate=Element.prototype.animate;Element.prototype.animate=function(...args){const motion=animate.apply(this,args);if(this.matches('.coding a[href="/docs/providers#tools-outside-the-catalog"] img')&&motion.id==='tool-in')window.badgeStarts++;return motion}`))

  for (const reducedMotion of ['no-preference', 'reduce']) test(`Logo grids enter once with ${reducedMotion} motion`, () => withPage({
    viewport: { width: 390, height: 844 }, reducedMotion,
  }, async page => {
    const marks = page.locator('.works .workspaces img')
    const show = () => marks.first().evaluate(img => img.scrollIntoView({ block: 'center', behavior: 'instant' }))
    await show()
    await expect.poll(() => marks.evaluateAll(all => all.every(img => img.naturalWidth > 0))).toBe(true)
    const starts = () => page.evaluate(() => window.toolStarts.length)
    const count = reducedMotion === 'reduce' ? 0 : await marks.count()
    await expect.poll(starts).toBe(count)
    await page.evaluate(() => scrollTo({ top: 0, behavior: 'instant' }))
    await expect(marks.first()).not.toBeInViewport()
    await show()
    await expect(marks.first()).toBeInViewport()
    await page.waitForTimeout(550)
    assert.equal(await starts(), count)
    await expect(marks.first()).toHaveCSS('opacity', '1')
    if (reducedMotion === 'no-preference') {
      await page.emulateMedia({ reducedMotion: 'reduce' })
      await expect.poll(() => marks.evaluateAll(rows => rows.every(img => !img.getAnimations().length))).toBe(true)
      await page.emulateMedia({ reducedMotion: 'no-preference' })
      assert.equal(await starts(), count)
    }
  }, `window.toolStarts = []
      const animate = Element.prototype.animate
      Element.prototype.animate = function (...args) {
        const motion = animate.apply(this, args)
        if (this.matches('.workspaces img') && motion.id === 'tool-in') window.toolStarts.push(motion)
        return motion
      }`))

  for (const [width, colorScheme, chatColumns, placeColumns] of [
    [320, 'light', 2, 2], [360, 'light', 2, 2], [390, 'dark', 2, 2],
    [480, 'dark', 2, 2], [736, 'light', 3, 3], [1024, 'light', 3, 3],
    [1280, 'dark', 3, 4], [1440, 'light', 3, 4],
  ]) test(`Chat and compute guides work without hover at ${width}px in ${colorScheme}`, () => withPage({ viewport: { width, height: 844 }, colorScheme, javaScriptEnabled: false }, async page => {
    const group = name => page.locator('.works section').filter({ has: page.getByRole('heading', { name, exact: true }) })
    const chat = group('Chat'), places = group('Where it runs')
    const model = await group('Models').locator('img').first().boundingBox()
    await expect(places.getByRole('link', { name: /^Claude Cloud/ })).toHaveCount(1)
    await expect(chat.locator('p')).toContainText('You choose whether it can start jobs or ask the leader.')
    await expect(places.locator('p').first()).toHaveText('Paid private beta. Request access. Pricing. Sign in if invited.')
    await expect(places.getByRole('link', { name: 'Sign in', exact: true })).toHaveAttribute('href', '/account')
    await expect(places.getByRole('link', { name: 'Request access', exact: true })).toHaveAttribute('href', '/contact?topic=spool-cloud')
    await expect(places.getByRole('link', { name: 'Pricing', exact: true })).toHaveAttribute('href', '/pricing')
    await expect(places.locator('.hosts a')).toHaveCount(14)
    await expect(places.locator('.guides')).toHaveCount(0)
    await expect(places.locator('.hosts')).toContainText('Colab GPUs')
    for (const name of ['Plan usage','Session reports','Compute pool']) await expect(places.getByRole('link',{name,exact:true})).toHaveCount(0)
    await expect(group('Models').locator('p')).toHaveText('Model services, gateways, local and cloud compute.')
    await expect(group('Models').getByRole('link',{name:/^Gemini/})).toHaveCount(1)
    await expect(group('Models').getByRole('link',{name:/^Gemini/})).toHaveAttribute('href','/docs/providers#antigravity')
    await expect(group('Models').getByRole('link',{name:/^Gemini/}).locator('img')).toHaveAttribute('src','/marks/gemini.svg')
    assert.deepEqual(readFileSync(join(out,'marks','gemini.svg')),readFileSync(at('../desktop/public/brands/gemini.svg')))
    const plain = readFileSync(join(out, 'llms.txt'), 'utf8').replaceAll('`', '')
    for (const [section, columns] of [[chat, chatColumns], [places, placeColumns]]) {
      const links = section.getByRole('list').getByRole('link')
      const cards = await links.evaluateAll(rows => rows.map(a => {
        const tip = a.getAttribute('aria-description'), box = a.getBoundingClientRect()
        const mark = a.querySelector('img'), icon = mark.getBoundingClientRect(), label = document.createRange()
        label.selectNodeContents([...a.childNodes].find(n => n.nodeType === Node.TEXT_NODE))
        return {
          name: label.toString(), left: icon.left, lines: label.getClientRects().length,
          tip, mark: mark.getAttribute('src'), target: a.getAttribute('href'),
          fits: a.scrollWidth <= a.clientWidth + 1 && box.height >= 44 && box.left >= 0 && box.right <= innerWidth + 1
            && box.width >= 44 && !!tip && !a.querySelector('.work-tip'),
        }
      }))
      assert.equal(cards[0].left, model.x, 'Marks line up with the model providers')
      assert.equal(new Set(cards.map(card => card.left)).size, columns)
      for (const { name, tip, mark, target, fits, lines } of cards) {
        assert.equal(lines, 1, name)
        assert.ok(fits, name + ' must fit a tap target without a visible caption')
        await expect(section.getByRole('link', { name, exact: true })).toHaveAccessibleDescription(tip)
        assert.ok(plain.includes('- ' + name + ': ' + tip), name)
        assert.ok(mark, name)
        assert.deepEqual(readFileSync(join(out, mark)), readFileSync(at((mark.endsWith('.png')?'../brand/website-marks/':'../desktop/public/brands/') + mark.split('/').pop())))
        const [file, id] = target.split('#')
        assert.ok(file.startsWith('/docs/'))
        if (id) assert.ok(readFileSync(join(out, file + '.html'), 'utf8').includes('id="' + id + '"'), target)
      }
      await expect.poll(() => links.evaluateAll(rows => rows.every(a => !a.querySelector('img') || a.querySelector('img').naturalWidth > 0))).toBe(true)
      await links.first().focus()
      await page.keyboard.press(browser.browserType().name() === 'webkit' ? 'Alt+Tab' : 'Tab')
      await expect(links.nth(1)).toBeFocused()
      for (const [name, mark, target, how] of section === chat ? [
        ['Telegram', 'telegram', '/docs/chat#set-it-up', /bot.*status/],
        ['Slack', 'slack', '/docs/chat#what-to-write', /usage.*direct message/],
        ['Discord', 'discord', '/docs/chat#set-it-up', /private message/],
        ['Gmail', 'gmail', '/docs/chat#set-it-up', /iCloud.*Fastmail/],
        ['Slack channels', 'slack', '/docs/bus#write-to-a-slack-channel', /Review.*replies/],
        ['iMessage', 'apple', '/docs/bus#send-through-imessage', /Mac shortcut.*reviewed.*one way/],
      ] : [
        ['Spool Cloud', 'spool', '/docs/hosted#spool-cloud', /^Sign in with GitHub if invited\.$/],
        ['NVIDIA GPUs', 'nvidia', '/docs/providers#local-models', /Ollama.*compatible.*untested/],
        ['Hosted agents', 'guide-hosted', '/docs/hosted#sessions-in-the-cloud', /Authorize.*improvement loop/],
        ['Claude Cloud', 'claude-code', '/docs/hosted#claude', /Claude Code.*subscription/],
        ['Codex Cloud', 'codex', '/docs/hosted#codex', /published environment.*[Cc]redits/],
        ['Grok Cloud', 'grok', '/docs/hosted#grok', /Grok Build API.*[Cc]redits/],
        ['Devin Cloud', 'devin', '/docs/hosted#devin', /ACU limit.*API session.*[Cc]redits/],
        ['Devin GPUs', 'devin', '/docs/hosted#devin-gpus', /16 GB NVIDIA T4.*in Devin.*eligible paid plans/],
        ['Colab GPUs', 'google-colab', '/docs/integrations#inspect-saved-google-colab-metadata', /Google AI Ultra.*saved specs only/],
      ]) {
        const found = cards.filter(card => card.name === name)
        assert.equal(found.length, 1, name)
        assert.equal(found[0].mark, '/marks/' + mark + (['google-colab','nvidia'].includes(mark) ? '.png' : '.svg'))
        assert.equal(found[0].target, target)
        assert.match(found[0].tip, how)
      }
    }
    for (const name of ['Mac', 'Linux', 'Windows', 'Tailscale', 'GitHub']) await expect(places.getByRole('link', { name: new RegExp('^' + name) })).toHaveCount(1)
    await places.getByRole('link', { name: 'Spool Cloud', exact: true }).click()
    await expect(page).toHaveURL(/\/docs\/hosted#spool-cloud$/)
    await expect(page.getByRole('link', { name: 'spoolsf.com/account', exact: true })).toHaveAttribute('href', 'https://spoolsf.com/account')
    await expect(page.getByText('Public hosted signup is not available', { exact:false })).toHaveCount(0)
  }))

  for (const [width, colorScheme] of [[320, 'light'], [390, 'dark'], [1280, 'light']]) test(`Coding agent labels fit their grid at ${width}px`, () => withPage({ viewport: { width, height: 844 }, colorScheme }, async page => {
    const section = page.locator('.works section').first()
    const rows = section.locator('a')
    for (const [name, mark] of [['Grok Build TUI', 'grok'], ['Grok Build ACP', 'cursor']]) {
      const row = section.getByRole('link', { name: new RegExp('^' + name) })
      await expect(row).toHaveCount(1)
      await expect(row.locator('img')).toHaveAttribute('src', '/marks/' + mark + '.svg')
      await expect(row).toHaveAttribute('href', /\/docs\/providers/)
    }
    await expect(section.getByRole('link', { name: /^Grok Build ACP/ })).toHaveAttribute('aria-description', 'Formerly Cursor.')
    const bounds = await rows.evaluateAll(links => links.map(link => {
      const text = Array.from(link.childNodes).find(node => node.nodeType === Node.TEXT_NODE && node.textContent.trim())
      const range = document.createRange()
      range.selectNodeContents(text)
      return { lines: range.getClientRects().length, fits: link.scrollWidth <= link.clientWidth + 1, height: link.getBoundingClientRect().height }
    }))
    assert.ok(bounds.every(row => row.lines <= 2 && row.fits && row.height >=44))
    if (width <=390) assert.equal(await rows.evaluateAll(links=>new Set(links.map(a=>Math.round(a.getBoundingClientRect().left))).size),2)
    else assert.ok(bounds.slice(0,35).every(row=>row.lines===1))
  }))

  for (const colorScheme of ['light','dark']) test(`All catalog marks load and fit each width in ${colorScheme}`, () => withPage({viewport:{width:320,height:844},colorScheme,reducedMotion:colorScheme==='dark'?'reduce':'no-preference'}, async page => {
    const links=page.locator('.works li a')
    await expect(links).toHaveCount(108)
    const images=links.locator('img')
    await expect(images).toHaveCount(108)
    await expect(links.locator('i')).toHaveCount(0)
    for(let i=0;i<108;i+=6) await images.nth(i).evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}))
    await images.last().evaluate(el=>el.scrollIntoView({block:'center',behavior:'instant'}))
    await expect.poll(()=>images.evaluateAll(imgs=>imgs.every(img=>img.naturalWidth>0))).toBe(true)
    await expect.poll(()=>images.evaluateAll(imgs=>imgs.every(img=>!img.getAnimations().length))).toBe(true)
    for (const width of [320,390,430,1280,1440]) {
      await page.setViewportSize({width,height:844})
      await expect.poll(()=>images.evaluateAll(imgs=>imgs.every(img=>img.naturalWidth>0&&!img.getAnimations().length))).toBe(true)
      const bad=await links.evaluateAll(rows=>rows.flatMap(a=>{
        const r=a.getBoundingClientRect(), img=a.querySelector('img'), mark=img.getBoundingClientRect()
        const fits=r.width>=44&&r.height>=44&&r.left>=0&&r.right<=innerWidth+1&&a.scrollWidth<=a.clientWidth+1
          &&img.alt===''&&mark.width>=23&&mark.height>=23&&a.contains(img)
        return fits?[]:[a.textContent]
      }))
      assert.deepEqual(bad,[],`catalog at ${width}px in ${colorScheme}`)
      const autohand=links.filter({hasText:'Autohand Code'}).locator('img')
      await expect.poll(()=>autohand.evaluate(img=>img.currentSrc.split('/').at(-1))).toBe(colorScheme==='dark'?'autohand-dark.svg':'autohand.svg')
      assert.ok(await autohand.evaluate(img=>img.clientWidth>=50&&img.clientHeight>=24&&Math.abs(img.clientWidth/img.clientHeight-img.naturalWidth/img.naturalHeight)<.03))
    }
    await expect(links.filter({hasText:'Colab GPUs'}).locator('img')).toHaveAttribute('src','/marks/google-colab.png')
  }))

  test('Every page fits into the window', async () => {
    const pages = readdirSync(out, { recursive: true }).filter(name => name.endsWith('.html'))
    const workers = Math.min(4, pages.length)
    let next = 0
    await Promise.all(Array.from({ length: workers }, () => withPage({}, async page => {
      while (next < pages.length) {
        const name = pages[next++]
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
    })))
  })
})

// After all others, because it measures time. A phone is about four times slower than what runs this.
describe('site speed', { skip: browser.browserType().name() !== 'chromium' && 'only Chromium says how long a task takes' }, () => {
  const watch = `window.tasks = []; window.observer = new PerformanceObserver(list => tasks.push(...list.getEntries())); observer.observe({ type: 'longtask', buffered: true })`
  /** The longest task while the thumb goes down that far. What else the computer does makes a task look
   * longer than it is, so the shorter of two times counts: how long it took, and how long the page worked. */
  const longest = async (page, height) => {
    const client = await page.context().newCDPSession(page)
    await client.send('Performance.enable', { timeDomain: 'threadTicks' })
    const worked = async () => 1000 * (await client.send('Performance.getMetrics')).metrics.find(row => row.name === 'TaskDuration').value
    // Loading the page can block once. Count what the thumb waits for.
    await page.evaluate(() => { window.scrollFrom = performance.now() })
    const work = [await worked()]
    let most = 0
    for (let y = 0; y < height; y += 60) {
      await page.evaluate(top => scrollTo({ top, behavior: 'instant' }), y)
      await wait(16)
      const took = await page.evaluate(() => Math.max(0, ...[...tasks.splice(0), ...observer.takeRecords()]
        .filter(task => task.startTime >= window.scrollFrom).map(task => task.duration)))
      work.push(await worked())
      // The page can hear of a task one step late.
      most = Math.max(most, Math.min(took, work.at(-1) - (work.at(-3) ?? work[0])))
    }
    return most
  }

  test('No task holds up the thumb', async () => {
    let most = Infinity
    for (let i = 0; i < 5 && most > 50; i++) {
      await withPage(phone, async page => {
        most = Math.min(most, await longest(page, await page.locator('#app').evaluate(el => el.offsetTop)))
      }, watch)
    }
    assert.ok(most <= 50, `the longest task takes ${most} ms`)
  })

  test('A task that does hold it up is found', async () => {
    await withPage(phone, async page => {
      // Of this time a busy computer gives the page only a part, and that part is what counts.
      await page.evaluate(() => addEventListener('scroll', () => {
        for (const from = performance.now(); performance.now() - from < 1000;);
      }, { once: true }))
      const most = await longest(page, 600)
      assert.ok(most > 50, `the longest task takes ${most} ms`)
    }, watch)
  })
})

test('Cumulative readings on the same UTC day can be read without hover', () => withPage({
  viewport: { width: 320, height: 720 }, hasTouch: true, javaScriptEnabled: false, reducedMotion: 'reduce',
}, async page => {
  const extra = mkdtempSync(join(out, 'history-'))
  const count = JSON.parse(readFileSync(join(out, 'counted.json')))
  count.read_at = '2028-01-03T02:14:11Z'
  count.changes += 42
  count.verified += 42
  count.last_7_days = { changes: 942, verified: 892 }
  count.history.rows.push([count.read_at, count.changes, count.verified, null])
  count.pace.rows.push([latest, 42, 42])
  writeFileSync(join(extra, 'counted.json'), JSON.stringify(count))
  execFileSync('node', [at('build.mjs'), extra, join(extra, 'counted.json')])
  await page.route('**/numbers', route => route.fulfill({ path: join(extra, 'numbers.html'), headers: { [policy.key]: policy.value } }))
  await page.goto('/numbers')

  const curve = page.locator('.curve').first()
  const points = curve.locator('.at text')
  await expect(points.nth(-2)).toContainText('Jan 3, 00:00 UTC')
  await expect(points.last()).toContainText('Jan 3, 02:14 UTC')
  const point = await points.last().boundingBox(), label = await curve.locator('.label.all').boundingBox()
  assert.ok(point.y + point.height <= label.y && point.x + point.width <= 320)
  await expect(curve.getByRole('img', { name: /02:14 UTC\. Cumulative change counts follow the chart/ })).toBeVisible()
  const summary = page.getByText('Cumulative change counts', { exact: true })
  await summary.tap()
  const table = page.getByRole('table', { name: 'Cumulative change counts' })
  await expect(table.getByRole('columnheader')).toHaveText(['As of (UTC)', 'Changes', 'Verified'])
  await expect(table.locator('tbody tr')).toHaveCount(count.history.rows.length)
  await expect(table.locator('tbody tr').first().locator('th, td')).toHaveText(['Jan 3, 2028 02:14:11', '93,642', '88,442'])
  await expect(table.locator('tbody tr').nth(1).locator('th, td')).toHaveText(['Jan 3, 2028 00:00:00', '93,600', '88,400'])
  assert.ok(await table.evaluate(el => el.getBoundingClientRect().right <= innerWidth))
  await summary.press('Space')
  await expect(table).toBeHidden()
  await summary.press('Enter')
  await expect(table).toBeVisible()
}))

test('the downloads section reuses the existing public count poll, retaining dated evidence',async()=>{
  const extra=mkdtempSync(join(tmpdir(),'spool-downloads-page-'))
  const started_at='2026-01-01T00:00:00Z', base=Date.parse(started_at)
  const receipt=(minute,download)=>{
    const read_at=new Date(base+minute*60000).toISOString().replace('.000Z','Z')
    return {version:1,repository:'ashlrai/spool',branch:'main',commit:'c'.repeat(40),started_at,read_at,changes:2,verified:1,
      history:{step:'hour',rows:[[read_at,2,1,null]]},pace:{bucket_seconds:900,rows:[[base/1000,2,1]]},...(download&&{downloads:download})}
  }
  const date=minute=>receipt(minute).read_at
  const count=(minute,app)=>({kind:'github_release_assets',observed_at:date(minute),total:app+3,
    platforms:{macOS:{app,cli:1},Linux:{app:0,cli:1},Windows:{app:0,cli:1}}})
  const initial={...receipt(1,count(1,7)),verified_since:started_at,written_by_loop:1,last_7_days:{changes:2,verified:1},minutes_to_land:5,releases:1,stars:1,
    projects_with_topic:0,people:[],people_without_account:0,agents:[{id:'claude',name:'Claude Code',changes:2}],lent:[]}
  writeFileSync(join(extra,'counted.json'),JSON.stringify(initial))
  execFileSync('node',[at('build.mjs'),extra,join(extra,'counted.json')])
  const c=await browser.newContext({baseURL:'https://spoolsf.com',viewport:{width:390,height:844}})
  let response=receipt(1,count(1,7)),calls=0,clock=1
  try{
    const numbersPolicy=siteConfig.headers.find(row=>row.source==='/numbers'&&row.missing?.length===1).headers[0]
    await c.route('**',route=>{
      const {pathname}=new URL(route.request().url())
      if(pathname==='/api/latest-numbers'){calls++;return route.fulfill({json:response})}
      assert.notEqual(pathname,'/api/latest-stars')
      return route.fulfill({path:join(extra,pathname==='/numbers'?'numbers.html':pathname.slice(1)),headers:{[numbersPolicy.key]:numbersPolicy.value}})
    })
    const page=await c.newPage()
    await page.clock.install({time:new Date(date(clock))})
    await page.goto('/numbers')
    const section=page.locator('[data-downloads]')
    await expect(section.locator('[data-download-total]')).toHaveText('10 file requests')
    await expect(section.locator('[data-download-note]')).toHaveText('Dated build download receipt:')
    await expect.poll(()=>calls).toBe(1)
    const updates=[
      [2,count(2,5),8,2], // lower, because a package can be removed
      [3,{...count(3,90),total:0},8,2], // malformed
      [4,count(2,99),8,2], // delayed
      [5,count(7,99),8,2], // future
      [6,null,8,2], // absent
      [7,count(7,0),3,7],
    ]
    for(const [minute,download,expected,observed] of updates){
      response=receipt(minute,download)
      await page.clock.fastForward(60_000)
      await expect.poll(()=>calls).toBe(minute)
      await expect(page.locator('[data-pace-at]')).toHaveAttribute('datetime',date(minute).replace('Z','.000Z'))
      await expect(section.locator('[data-download-total]')).toHaveText(expected+' file requests')
      await expect(section.locator('[data-download-at]')).toHaveAttribute('datetime',date(observed))
    }
    await expect(section.locator('[data-download-note]')).toHaveText('Latest accepted download receipt:')
    await expect(section.locator('[data-download-cell]')).toHaveText(['0','1','0','1','0','1','0','3'])
    await expect(page.locator('h1')).toHaveText('1 verified changes')
    assert.equal(calls,7)
  }finally{await c.close();rmSync(extra,{recursive:true})}
})
