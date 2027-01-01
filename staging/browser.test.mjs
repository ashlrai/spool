import test, { after } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { fixture, simulatedEmail, first, origin, start, callback, signout } from './fixture.mjs'

const { chromium, expect, webkit } = createRequire(new URL('../desktop/package.json', import.meta.url))('playwright/test')
const executablePath = process.env.SPOOL_TEST_CHROME
const engine = executablePath || process.platform !== 'darwin' ? chromium : webkit
const browser = await engine.launch({ executablePath })
after(() => browser.close())

async function preview(t, options = {}, f = fixture()) {
  const errors = [], paths = []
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
  await expect(page.getByText('Signed in as @invited', { exact: true })).not.toBeFocused()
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

test('the preview explains how to check a linked project without claiming a standby is ready', async t => {
  const { page, enter, leave, f, paths } = await preview(t, { viewport: { width: 320, height: 568 } })
  const help = page.getByText('Check a linked project', { exact: true })
  const command = page.getByText('spool cloud status', { exact: true })
  assert.equal(await help.isVisible(), false)
  await enter.click()
  await leave.waitFor()
  const member = page.locator('#member')
  const initial = await member.innerText()
  assert.match(initial, /Keep Spool running on your computer/)
  assert.match(initial, /can’t tell if a standby can take over/)

  // A link in the underlying store is outside this preview's scope.
  const { user_id } = await f.records.userByGithub('42')
  await f.records.addFactory({ user_id, factory_id: 'linked-project' })
  await page.reload()
  await leave.waitFor()
  assert.equal(await member.innerText(), initial)
  assert.equal(await command.isVisible(), false)
  await help.click()
  assert.equal(await command.isVisible(), true)
  assert.match(await member.innerText(), /pool\.json.*last reported lease/)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  assert.equal(paths.some(path => path.startsWith('/api/cloud/')), false)
  await leave.click()
  await enter.waitFor()
  assert.equal(await command.isVisible(), false)
})

test('a stalled account check after GitHub can be retried without signing in again', async t => {
  const { page, enter, leave, f, paths } = await preview(t, { viewport: { width: 320, height: 300 } })
  // Let the callback set its cookie, then leave the first account request unanswered.
  const account = origin + '/api/account'
  await page.route(account, () => {}, { times: 1 })
  const checking = page.waitForRequest(account)
  await enter.click()
  await checking
  await page.clock.fastForward(10_000)
  const retry = page.getByRole('button', { name: 'Try again' })
  await retry.waitFor()
  assert.equal(await page.getByRole('status').textContent(), 'The sign-in check timed out.')
  assert.equal(await page.locator('#login').textContent(), '')
  assert.equal(await enter.isVisible(), false)
  await page.keyboard.press('Tab')
  await expect(retry).toBeFocused()
  await page.keyboard.press('Enter')
  await leave.waitFor()
  assert.equal(await page.locator('#login').textContent(), '@invited')
  const identity = page.getByText('Signed in as @invited', { exact: true })
  await expect(identity).toBeFocused()
  await expect(identity).toBeInViewport()
  await page.keyboard.press('Tab')
  await expect(page.getByText('Check a linked project', { exact: true })).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(page.getByText('spool cloud status', { exact: true })).toBeVisible()
  assert.deepEqual(paths.filter(path => path === start || path === callback), [start, callback])
  assert.equal(f.calls.length, 2)
})

test('a narrow dark page fits, shows errors without exposing the ID and clears on expiry', async t => {
  const { page, enter, leave, f, context } = await preview(t, {
    viewport: { width: 320, height: 568 }, colorScheme: 'dark',
  })
  const recovery = page.getByText(/If GitHub chose another account/)
  assert.equal(await recovery.isVisible(), false)
  f.person.id = 43
  await enter.click()
  await page.getByText('Sign-in failed.', { exact: false }).waitFor()
  assert.match(await page.getByRole('status').innerText(), /See help below/)
  assert.equal(await recovery.isVisible(), true)
  assert.match(await recovery.innerText(), /switch to the invited one on GitHub/)
  assert.doesNotMatch(await page.innerText('body'), /@invited/)
  assert.deepEqual(await context.cookies(), [])
  assert.equal(await leave.isVisible(), false)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  f.person.id = 42
  f.person.login = 'a-long-synthetic-invited-name-for-mobile'
  await enter.click()
  await leave.waitFor()
  assert.equal(await recovery.isVisible(), false)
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

test('sign-in help explains the invitation and recovery without offering another way in', async t => {
  const { page, enter, leave, paths, f } = await preview(t, {
    viewport: { width: 320, height: 568 }, colorScheme: 'dark',
  })
  const help = page.locator('#guest summary')
  assert.equal(await page.getByRole('heading').textContent(), 'Sign in')
  assert.equal(await help.textContent(), 'Need help signing in?')
  assert.ok((await help.boundingBox()).height >= 44)
  await page.keyboard.press('Tab')
  await page.keyboard.press('Tab')
  assert.ok(await help.evaluate(el => el === document.activeElement))
  await page.keyboard.press('Enter')
  const details = page.locator('details[open]')
  await details.waitFor()
  const copy = await details.innerText()
  assert.match(copy, /email, Google or phone/i)
  assert.match(copy, /two-factor.*GitHub/i)
  assert.match(copy, /recover.*GitHub/i)
  assert.deepEqual(await page.getByRole('link').allTextContents(), ['Sign in with GitHub'])
  assert.equal(await page.locator('form, input, button:visible').count(), 0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  assert.deepEqual(paths, ['/account', '/api/account'])
  assert.deepEqual(f.calls, [])
  await enter.click()
  await leave.waitFor()
  assert.equal(await help.isVisible(), false)
  assert.equal(await page.getByRole('heading').textContent(), 'Account')
  await leave.click()
  await enter.waitFor()
  assert.equal(await details.count(), 0)
})

test('a sign-in email keeps one selectable code and no remote content on a narrow screen', async t => {
  const raw = readFileSync(new URL('./email-code.html', import.meta.url), 'utf8')
  assert.deepEqual(raw.match(/{{.*?}}/g), ['{{ .Token }}'])
  const context = await browser.newContext({ offline: true, serviceWorkers: 'block', viewport: { width: 320, height: 568 } })
  t.after(() => context.close())
  const requests = []
  await context.route('**/*', route => { requests.push(route.request().url()); return route.abort() })
  const page = await context.newPage()
  await page.setContent(raw.replace('{{ .Token }}', '012345'))
  assert.equal(await page.getByRole('heading').textContent(), 'Your sign-in code')
  assert.equal(await page.locator('code').evaluate(el => {
    const selection = window.getSelection()
    selection.selectAllChildren(el)
    return selection.toString()
  }), '012345')
  assert.match(await page.innerText('body'), /never share/i)
  assert.equal(await page.locator('a, img, form, script, iframe').count(), 0)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  assert.deepEqual(requests, [])
})

async function linkEmail(t) {
  const provider = simulatedEmail()
  const { page, leave, enter, f, context } = await preview(t, {
    viewport: { width: 320, height: 568 }, colorScheme: 'dark',
  }, fixture(provider))
  const trial = '/api/auth/email'
  const title = async text => {
    await page.getByRole('heading', { name: text, exact: true }).waitFor()
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  }
  const press = name => page.getByRole('button', { name, exact: true }).click()
  async function verify(totp = '065432') {
    await press('Request test code')
    for (const [label, code] of [['Email code', '012345'], ['Authenticator code', totp]]) {
      const input = page.getByLabel(label, { exact: true })
      await input.waitFor()
      await page.waitForFunction(() => document.activeElement?.id === 'code')
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
      assert.ok((await input.boundingBox()).height >= 44)
      assert.equal(await input.getAttribute('autocomplete'), 'one-time-code')
      assert.equal(await input.evaluate(el => el === document.activeElement), true)
      await expect(input).toHaveAccessibleDescription(await page.getByText(/six digits/).innerText())
      await input.fill(code.slice(0, -1))
      await input.press('Enter')
      assert.ok(await input.evaluate(el => el === document.activeElement && el.validity.patternMismatch))
      assert.equal(await input.getAttribute('title'), 'Enter six digits.')
      await input.fill(code)
      await input.press('Enter')
    }
  }

  await enter.click()
  await leave.waitFor()
  await page.goto(trial)
  await title('Link a test email')
  assert.match(await page.innerText('body'), /Offline simulation.*No email is sent/s)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  await verify()
  await title('Confirm the link')
  await press('Link test email')
  await title('Test email linked')
  return { page, f, context, enter, leave, provider, title, press, verify, trial }
}

test('the offline email trial links explicitly and completes both checks without a Spool session', async t => {
  const { page, f, context, enter, leave, provider, title, press, verify, trial } = await linkEmail(t)
  await page.getByRole('link', { name: 'Back to account' }).click()
  await leave.click()
  await enter.waitFor()
  f.events.length = 0
  await page.goto(trial)
  await title('Sign in with email')
  await verify()
  await title('Test sign-in complete')
  assert.equal(f.events.includes('createSession'), false)
  const cookies = await context.cookies()
  assert.equal(cookies.length, 1)
  assert.equal(cookies[0].name, '__Host-spool_email_trial')
  assert.ok(cookies[0].secure && cookies[0].httpOnly)
  assert.deepEqual(await page.evaluate(() => [document.cookie, localStorage.length, sessionStorage.length]), ['', 0, 0])
  assert.doesNotMatch(await page.content(), /012345|065432|test-subject|test-identity|test-session|test-factor|challenge-/)
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  const headers = { cookie: cookies[0].name + '=' + cookies[0].value }
  assert.equal((await f.ask('/api/account', { headers })).status, 401)
  await press('End simulation')
  await title('Simulation ended')
  assert.deepEqual(await context.cookies(), [])
  assert.equal(provider.calls.filter(name => name === 'out-local').length, 2)
  assert.equal(provider.attempt, 2)
})

test('the owner pauses and restores the same test email with an approved replacement', async t => {
  const { page, f, enter, leave, provider, title, press, verify, trial } = await linkEmail(t)
  const original = await f.records.userByGithub('42')
  const back = page.getByRole('link', { name: 'Back to account' })
  async function signInAgain() {
    await back.click()
    await leave.click()
    await enter.click()
    await leave.waitFor()
    await page.goto(trial)
  }

  await signInAgain()
  await title('Pause email sign-in?')
  await press('Pause email sign-in')
  await title('Email sign-in paused')
  assert.equal(await page.locator('form').count(), 0)
  provider.person.factors[0].id = 'replacement'
  provider.authenticatorCode = '045678'
  assert.ok(f.approveReplacement({ ...provider.emailInvite, factorId: 'replacement' }))
  await page.reload()
  await title('Sign in again with GitHub')
  assert.equal(await page.locator('form').count(), 0)
  await signInAgain()
  await title('Restore email sign-in')
  f.events.length = 0
  await verify('045678')
  await title('Confirm recovery')
  await press('Restore test email')
  await title('Test email linked')
  assert.equal((await f.records.userByGithub('42')).user_id, original.user_id)
  assert.equal(f.events.some(name => ['createSession', 'upsertUser', 'deleteSession'].includes(name)), false)
  assert.equal(provider.calls.filter(name => name === 'out-local').length, 2)
  assert.doesNotMatch(await page.content(), /045678|test-identity|test-subject|test-factor|replacement/)
})
