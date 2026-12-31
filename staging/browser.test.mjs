import test, { after } from 'node:test'
import assert from 'node:assert/strict'
import { createRequire } from 'node:module'
import { fixture, first, origin, start, callback, signout } from './fixture.mjs'

const { chromium, webkit } = createRequire(new URL('../desktop/package.json', import.meta.url))('playwright')
const executablePath = process.env.SPOOL_TEST_CHROME
const engine = executablePath || process.platform !== 'darwin' ? chromium : webkit
const browser = await engine.launch({ executablePath })
after(() => browser.close())

async function preview(t, options = {}) {
  const f = fixture(), errors = [], paths = []
  const context = await browser.newContext({ baseURL: origin, serviceWorkers: 'block', offline: true, ...options })
  t.after(async () => {
    await context.close()
    assert.deepEqual(errors, [])
  })
  await context.route('**/*', async route => {
    try {
      const request = route.request()
      const url = new URL(request.url())
      assert.equal(url.origin, origin)
      paths.push(url.pathname)
      const reply = await f.ask(url.pathname + url.search, {
        method: request.method(), headers: await request.allHeaders(), body: request.postDataBuffer() ?? undefined,
      })
      const headers = Object.fromEntries(reply.headers)
      if (headers['set-cookie']) headers['set-cookie'] = reply.headers.getSetCookie().join('\n')
      if (url.pathname === start && reply.status === 303) {
        // Simulate the provider's return before the browser can request any external URL.
        const authorize = new URL(headers.location)
        assert.equal(authorize.origin + authorize.pathname, 'https://github.com/login/oauth/authorize')
        assert.equal(authorize.searchParams.get('redirect_uri'), origin + callback)
        headers.location = origin + callback + '?code=synthetic&state=' + authorize.searchParams.get('state')
      }
      // Chromium can send a redirected request past an offline route. Navigate on the
      // same origin in a fresh request instead. The HTTP test covers actual 303 framing.
      if (headers.location) {
        assert.equal(reply.status, 303)
        assert.equal(new URL(headers.location).origin, origin)
        const target = headers.location.replaceAll('&', '&amp;').replaceAll('"', '&quot;')
        delete headers.location
        headers['content-type'] = 'text/html; charset=utf-8'
        return await route.fulfill({ status: 200, headers, body: '<meta http-equiv="refresh" content="0;url=' + target + '">' })
      }
      await route.fulfill({ status: reply.status, headers, body: await reply.text() })
    } catch (error) {
      errors.push(error.message)
      await route.abort()
    }
  })
  const page = await context.newPage()
  page.setDefaultTimeout(5000)
  page.on('pageerror', error => errors.push(error.message))
  page.on('console', line => { if (/content security policy/i.test(line.text())) errors.push(line.text()) })
  await page.clock.install({ time: new Date(first * 1000) })
  const enter = page.getByRole('link', { name: 'Sign in with GitHub' })
  const leave = page.getByRole('button', { name: 'Sign out' })
  await page.goto('/account')
  await enter.waitFor()
  return { page, f, enter, leave, paths, context }
}

test('a private browser can sign in and out with no other routes, scripts or persistent storage', async t => {
  const { page, enter, leave, paths, context } = await preview(t)
  await page.keyboard.press('Tab')
  assert.equal(await enter.evaluate(el => el === document.activeElement), true)
  await page.keyboard.press('Enter')
  await leave.waitFor()
  assert.equal(await page.locator('#login').textContent(), '@invited')
  assert.equal(await page.locator('time').getAttribute('datetime'), new Date((first + 90) * 1000).toISOString())
  assert.deepEqual(await page.evaluate(() => [document.cookie, localStorage.length, sessionStorage.length]), ['', 0, 0])
  const cookies = await context.cookies()
  assert.equal(cookies.length, 1)
  assert.equal(cookies[0].name, 'spool_session')
  assert.ok(cookies[0].secure && cookies[0].httpOnly && cookies[0].sameSite === 'Lax')
  await leave.click()
  await page.getByText('Signed out.', { exact: true }).waitFor()
  assert.equal(await page.locator('#login').textContent(), '')
  assert.deepEqual(await context.cookies(), [])
  assert.deepEqual(paths, ['/account', '/api/account', start, callback, '/account', '/api/account', signout])
})

test('a narrow dark page fits, shows errors without exposing the ID and clears on expiry', async t => {
  const { page, enter, leave, f, context } = await preview(t, {
    viewport: { width: 320, height: 568 }, colorScheme: 'dark',
  })
  f.person.id = 43
  await enter.click()
  await page.getByText('Sign-in failed.', { exact: false }).waitFor()
  assert.deepEqual(await context.cookies(), [])
  assert.equal(await leave.isVisible(), false)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  f.person.id = 42
  f.person.login = 'a-long-synthetic-invited-name-for-mobile'
  await enter.click()
  await leave.waitFor()
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  assert.ok((await leave.boundingBox()).height >= 44)
  f.clock.ms += 90_000
  await page.clock.fastForward(90_000)
  await page.getByText('Preview access has ended.').waitFor()
  assert.equal(await page.locator('#login').textContent(), '')
  assert.equal(await leave.isVisible(), false)
  assert.equal((await page.reload()).status(), 503)
})

test('a failed sign-out hides the login and requires a fresh session check', async t => {
  const { page, enter, leave, f } = await preview(t)
  f.person.login = '<b>synthetic</b>'
  await enter.click()
  await leave.waitFor()
  assert.equal(await page.locator('#login').textContent(), '@<b>synthetic</b>')
  assert.equal(await page.locator('#login b').count(), 0)
  const remove = f.store.deleteSession
  f.store.deleteSession = () => { throw new Error('private detail') }
  await leave.click()
  const retry = page.getByRole('button', { name: 'Try again' })
  await retry.waitFor()
  assert.equal(await page.locator('#login').textContent(), '')
  assert.doesNotMatch(await page.innerText('body'), /private detail|synthetic|Signed out\./)
  f.store.deleteSession = remove
  await retry.click()
  await leave.waitFor()
  await leave.click()
  await enter.waitFor()
})

test('restoring the page after withdrawal never restores an old account', async t => {
  const { page, enter, leave, f } = await preview(t)
  await enter.click()
  await leave.waitFor()
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true })))
  assert.equal(await page.locator('#login').textContent(), '')
  delete f.env.SPOOL_STAGING_GITHUB_ID
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true })))
  await page.getByText('This preview is unavailable.').waitFor()
  assert.equal(await leave.isVisible(), false)
  assert.equal(await enter.isVisible(), false)
  assert.equal(await page.locator('#login').textContent(), '')
})
