// The website in a browser: each visitor gets the right file, and nothing is cut off.
// It needs desktop/node_modules. Run node --test site/page.test.mjs
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, describe, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const { expect, ...engines } = createRequire(new URL('../desktop/', import.meta.url))('@playwright/test')
const at = name => fileURLToPath(new URL(name, import.meta.url))
const out = mkdtempSync(join(tmpdir(), 'spool-site-'))
// Numbers as large as they may get, one moment for each week of two years.
const rows = Array.from({ length: 105 }, (_, week) => [new Date(Date.UTC(2026, 0, 5) + week * 7 * 864e5).toISOString(), week * 900, week * 850, week * 90])
writeFileSync(join(out, 'counted.json'), JSON.stringify({
  repository: 'ashlrai/spool', commit: 'c'.repeat(40), started_at: rows[0][0], read_at: rows.at(-1)[0], changes: 93600, verified: 88400, verified_since: rows[1][0],
  written_by_loop: 70000, last_7_days: { changes: 900, verified: 850 }, minutes_to_land: 38, releases: 120, stars: 9360, projects_with_topic: 3, people: ['somebody'], people_without_account: 0,
  agents: [{ id: 'claude', name: 'Claude Code', changes: 60000 }, { id: 'agy', name: 'Antigravity', changes: 30 }], lent: [], history: { step: 'week', rows },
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
const { apps } = JSON.parse(readFileSync(at('release.json')))
const policy = JSON.parse(readFileSync(at('vercel.json'))).headers[0].headers[0]
// Safari's engine on a Mac and Chrome's elsewhere, as in the tests of the app.
const chrome = process.env.SPOOL_TEST_CHROME
const browser = await engines[chrome || process.platform !== 'darwin' ? 'chromium' : 'webkit'].launch({ executablePath: chrome })
after(async () => {
  await browser.close()
  rmSync(out, { recursive: true })
})

/** Open the first page from disk, with the server's security policy. */
async function withPage({ missing, ...options }, fn, first = '') {
  const context = await browser.newContext({ baseURL: 'https://spool.ashlr.ai', ...options })
  const wrong = []
  try {
    await context.addInitScript(first)
    await context.route('**', route => {
      const { pathname } = new URL(route.request().url())
      if (missing?.test(pathname)) return route.abort()
      const name = pathname === '/' ? 'index.html' : pathname.includes('.') ? pathname : `${pathname}.html`
      return route.fulfill({ path: join(out, name), headers: { [policy.key]: policy.value } })
    })
    const page = await context.newPage()
    page.on('pageerror', error => wrong.push(error.message))
    page.on('console', line => line.type() === 'error' && wrong.push(line.text()))
    await page.goto('/')
    await fn(page)
    assert.deepEqual(wrong.filter(text => !missing || !/load resource|loading/i.test(text)), [])
  } finally {
    await context.close()
  }
}

const says = architecture => `Object.defineProperty(navigator, 'userAgentData', {value:
  ${architecture && `{getHighEntropyValues: async () => ({architecture: '${architecture}'})}`}})`

/** The way through the story, step by step, each time after the picture has come to rest: which words are there, where,
    and whether the picture keeps clear of them. */
const walk = page => page.evaluate(async () => {
  const [story, stage, canvas, first] = ['.story', '.stage', '.stage canvas', '.story > .step'].map(name => document.querySelector(name))
  const parts = [...document.querySelectorAll('.words .step')], end = story.offsetHeight - stage.offsetHeight, places = []
  for (let i = 1; i < 16; i++) {
    scrollTo({ top: first.offsetHeight + (end - first.offsetHeight) * i / 16, behavior: 'instant' })
    await new Promise(done => setTimeout(done, 900))
    await Promise.all(story.getAnimations({ subtree: true }).map(change => change.finished.catch(() => {})))
    const shown = parts.filter(part => getComputedStyle(part).opacity > 0), words = shown[0]?.getBoundingClientRect()
    if (!words) continue // The first picture has its words above it.
    const scale = canvas.width / innerWidth, beside = words?.right < innerWidth * .7
    const painted = (x, y, w, h) => canvas.getContext('2d').getImageData(x * scale, y * scale, w * scale, h * scale).data.some(Boolean)
    places.push({
      still: Math.abs(stage.getBoundingClientRect().top) < 1, part: shown.map(part => parts.indexOf(part)).join(), top: Math.round(words?.top),
      whole: words?.top >= 0 && Math.max(...[...shown[0].children].map(el => el.getBoundingClientRect().bottom)) <= innerHeight,
      clear: beside ? !painted(0, 0, words.right, innerHeight) : !painted(0, words?.top, innerWidth, innerHeight - words?.top),
      drawn: beside ? painted(words.right, 0, innerWidth - words.right, innerHeight) : painted(0, 0, innerWidth, words?.top),
    })
  }
  return places
})

/** Goes through the story like a thumb that rests now and then: which of its four pictures move while they are there. */
const moving = page => page.evaluate(async () => {
  const story = document.querySelector('.story'), steps = [...story.querySelectorAll('.step')], moved = [false, false, false, false]
  const look = () => {
    const pictures = [...story.querySelectorAll('canvas')].filter(el => el.clientHeight), now = steps.findIndex(el => el.matches('.now'))
    return Object.fromEntries(pictures.flatMap((el, i) => {
      const { top, bottom } = el.getBoundingClientRect()
      return bottom > 40 && top < innerHeight - 40 ? [[pictures.length > 1 ? i : Math.max(0, now), el.toDataURL()]] : []
    }))
  }
  const wait = ms => new Promise(done => setTimeout(done, ms))
  for (let i = 0; i < 12; i++) {
    scrollTo({ top: story.offsetHeight * i / 12, behavior: 'instant' })
    await wait(500)
    const before = look()
    await wait(300)
    for (const [i, picture] of Object.entries(look())) moved[i] ||= picture !== (before[i] ?? picture)
  }
  return moved
})

describe('site pages', { concurrency: 6 }, () => {
  for (const [who, userAgent, architecture, system, target] of [
    ['A Mac', 'Macintosh; Intel Mac OS X 10_15_7) Safari/605.1.15', undefined, 'macOS', 'aarch64-apple-darwin'],
    ['A Mac that says Intel', 'Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0.0.0', 'x86', 'macOS', 'x86_64-apple-darwin'],
    ['Windows', 'Windows NT 10.0; Win64; x64; rv:140.0) Firefox/140.0', undefined, 'Windows', 'x86_64-pc-windows-msvc'],
    ['Windows that says Arm', 'Windows NT 10.0; Win64; x64) Edg/140.0.0.0', 'arm', 'Windows', 'aarch64-pc-windows-msvc'],
    ['Ubuntu', 'X11; Ubuntu; Linux x86_64; rv:140.0) Firefox/140.0', undefined, 'Linux', 'x86_64-unknown-linux-gnu'],
  ]) test(`${who} gets its file with one click`, () => withPage({ userAgent: `Mozilla/5.0 (${userAgent}` }, async page => {
    await expect(page.getByLabel(system)).toBeChecked()
    await expect(page.locator('#download')).toHaveText(`Download for ${system}`)
    await expect(page.locator('#download .mark')).toHaveCSS('mask-image', new RegExp(`/systems/${system.toLowerCase()}.svg`))
    // One button here too. The file for the other processor stays beside it.
    for (const button of ['#download', '.files .button:visible']) await expect(page.locator(button)).toHaveAttribute('href', apps[target].url)
    await expect(page.locator('.files a:visible')).toHaveCount(2)
  }, says(architecture)))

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

  for (const [width, height] of [[320, 568], [360, 640], [390, 780], [430, 932], [844, 390], [820, 1180]]) {
    test(`On a screen of ${width} by ${height} the words stay with their picture`, () => withPage({ viewport: { width, height } }, async page => {
      await expect(page.locator('.pinned')).toBeAttached()
      const places = await walk(page), [{ top }] = places
      for (const place of places) assert.ok(place.still && place.whole && place.clear && place.drawn && Math.abs(place.top - top) < 2, JSON.stringify(place))
      // One text at a time, one after the other.
      assert.deepEqual([...new Set(places.map(place => place.part))], ['0', '1', '2'])
    }))
  }

  for (const [what, options, first] of [
    ['a phone', { viewport: { width: 390, height: 844 } }],
    ['a phone with the letters at 125 %', { viewport: { width: 312, height: 675 } }],
    ['a phone with the letters at 150 %', { viewport: { width: 260, height: 480 } }],
    ['a phone that does not get the marks', { viewport: { width: 390, height: 844 }, missing: /logos|mark/ }],
    ['a phone from before round corners', { viewport: { width: 390, height: 844 } }, 'delete CanvasRenderingContext2D.prototype.roundRect'],
  ]) test(`The story moves wherever the thumb rests, on ${what}`, () => withPage(options, async page => {
    assert.deepEqual(await moving(page), [true, true, true, true])
  }, first))

  test('Less motion means none, until somebody asks for it', () => withPage({ viewport: { width: 390, height: 844 }, reducedMotion: 'reduce' }, async page => {
    await expect(page.locator('.story canvas.seen').first()).toHaveCSS('opacity', '1')
    assert.deepEqual(await moving(page), [false, false, false, false])
    await page.getByRole('button', { name: 'Show it moving' }).click()
    await expect(page.locator('.pinned')).toBeAttached()
    assert.deepEqual(await moving(page), [true, true, true, true])
  }))

  test('A phone can say what it does with the page', () => withPage({ viewport: { width: 390, height: 844 }, reducedMotion: 'reduce' }, async page => {
    await page.goto('/look')
    const said = page.locator('body > div:last-child')
    await expect(said).toContainText('Done', { timeout: 20_000 })
    for (const line of [/^Less motion: asked for/m, /^Window: 390 by 844/m, /^Letters: here/m, /^Drawn: \d+ times a second/m, /^Story: plain calm, drawn 0, /m, /^Wrong: nothing/m]) {
      await expect(said).toContainText(line)
    }
  }))

  test('Without room, motion or a script each part follows the last', async () => {
    for (const [options, pictures] of [
      [{ viewport: { width: 240, height: 420 } }, 4], // as with very large letters
      [{ viewport: { width: 390, height: 780 }, reducedMotion: 'reduce' }, 4],
      [{ viewport: { width: 390, height: 780 }, javaScriptEnabled: false }, 0],
    ]) {
      await withPage(options, async page => {
        await expect(page.locator('.story canvas:visible')).toHaveCount(pictures)
        const parts = await page.locator('.step').all(), boxes = []
        for (const part of parts) {
          await expect(part).toHaveCSS('opacity', '1')
          boxes.push(await part.boundingBox())
        }
        boxes.slice(1).forEach((box, i) => assert.ok(box.y >= boxes[i].y + boxes[i].height, `part ${i + 1} lies on the one before`))
        if (!pictures) assert.ok(boxes[1].y - boxes[0].y - boxes[0].height < 100, 'an empty place where the picture would be')
        else assert.deepEqual(await page.evaluate(() => [...document.querySelectorAll('.story canvas')].map(el => (
          el.getContext('2d').getImageData(0, 0, el.width, el.height).data.some(Boolean)))), Array(4).fill(true))
      })
    }
  })

  test('The night opens as a table over the page', () => withPage({ viewport: { width: 390, height: 780 } }, async page => {
    const night = page.locator('details', { hasText: 'The night as a table' })
    await expect(page.locator('.pinned')).toBeAttached()
    await night.locator('summary').focus() // The keyboard brings the words along.
    await expect(night.locator('xpath=..')).toHaveCSS('opacity', '1')
    const before = await page.evaluate(() => scrollY)
    for (const close of [() => night.getByText('The night as a table').click(), () => page.mouse.click(195, 60)]) {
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

  test('On a phone there is room for a finger', () => withPage({ viewport: { width: 390, height: 780 } }, async page => {
    for (const thing of await page.locator('nav a, .actions a, summary, .views label, .systems label, .files a, .copy .button').all()) {
      if (await thing.isVisible()) assert.ok((await thing.boundingBox()).height >= 44, `${await thing.textContent()} is too low`)
    }
    await page.goto('/docs')
    for (const thing of await page.locator('dt a, .pages a:visible').all()) {
      assert.ok((await thing.boundingBox()).height >= 44, `${await thing.textContent()} is too low`)
    }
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
    for (const box of await page.locator('.copy').filter({ has: page.getByRole('button', { name: 'Send' }) }).all()) {
      await box.getByRole('button', { name: 'Send' }).click()
      assert.equal(await page.evaluate(() => window.shared), await box.locator('code').textContent())
    }
    await expect(page.getByRole('button', { name: 'Send' })).toHaveCount(2)
  }, `Object.defineProperties(navigator, {
    share: {value: async ({ text }) => { window.shared = text }}, maxTouchPoints: {value: 5}})`))

  test('The thread of the numbers has its words in the window and says each moment', () => withPage({ reducedMotion: 'reduce' }, async page => {
    await page.goto('/numbers')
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
