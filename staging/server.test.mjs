import test from 'node:test'
import assert from 'node:assert/strict'
import { createServer, request as httpRequest } from 'node:http'
import { once } from 'node:events'
import { sha256 } from '../site/lib/cloud.mjs'
import { requestCode } from './delivery.mjs'
import { stagingServer } from './server.mjs'
import { fixture, simulatedEmail, first, origin, start, callback, session, account, signout, pair } from './fixture.mjs'

function safe(response) {
  assert.match(response.headers.get('cache-control'), /no-store/)
  assert.equal(response.headers.get('vercel-cdn-cache-control'), 'no-store')
  assert.equal(response.headers.get('referrer-policy'), 'no-referrer')
  assert.equal(response.headers.get('x-frame-options'), 'DENY')
  assert.equal(response.headers.get('access-control-allow-origin'), null)
  assert.match(response.headers.get('x-robots-tag'), /noindex/)
  const policy = response.headers.get('content-security-policy')
  assert.match(policy, /default-src 'none'/)
  assert.match(policy, /frame-ancestors 'none'/)
  assert.doesNotMatch(policy, /unsafe|https:/)
}
async function closed(reply, status = 503) {
  assert.equal(reply.status, status)
  safe(reply)
  assert.equal(reply.headers.get('location'), null)
  assert.equal(reply.headers.get('set-cookie'), null)
  assert.doesNotMatch(await reply.text(), /invited|synthetic|github_id|csrf|private detail|<html/i)
}
const post = (cookie, data, site = origin) => ({
  method: 'POST', headers: { cookie, origin: site, 'content-type': 'application/json' }, body: JSON.stringify(data),
})

test('nothing starts without explicit preview settings and all three injected capabilities', async () => {
  const request = new Request(origin + '/account')
  for (const input of [undefined, null, {}, { env: {} }]) await closed(await stagingServer(input)(request))
  for (const key of ['store', 'verifyIngress', 'fetcher', 'env']) {
    const f = fixture()
    delete f.options[key]
    await closed(await f.ask('/account'))
    assert.deepEqual(f.events, [])
    assert.deepEqual(f.calls, [])
  }
  for (const key of Object.keys(fixture().env)) {
    const f = fixture()
    delete f.env[key]
    await closed(await f.ask(start))
    assert.deepEqual(f.events, [])
  }
})

test('ambiguous origins, deployments, identities, clocks, expiries and extra settings stay closed', async () => {
  for (const changes of [
    ...['production', 'development', 'Preview', ''].map(VERCEL_ENV => ({ VERCEL_ENV })),
    ...['', '*', 'two values'].map(SPOOL_STAGING_PROJECT_ID => ({ SPOOL_STAGING_PROJECT_ID })),
    ...['https://spoolsf.com', 'https://www.spoolsf.com', 'https://staging.spoolsf.com', 'https://spool.ashlr.ai',
      'http://pilot.example.invalid', 'https://*.example.invalid', 'https://me@pilot.example.invalid',
      'https://127.0.0.1', 'https://[::1]', 'https://localhost', 'https://bad..invalid',
      origin + ':443', origin + ':8080', origin + '.', origin + '/', origin + '?a', origin + '#x',
    ].map(SPOOL_STAGING_ORIGIN => ({ SPOOL_STAGING_ORIGIN })),
    ...['', '0', 42, '-1', ' 42', '42 ', '042', '1.2', '*', '42,43', '9007199254740992']
      .map(SPOOL_STAGING_GITHUB_ID => ({ SPOOL_STAGING_GITHUB_ID })),
    ...['', 'never', first + 10, String(first), String(first - 1), String(first * 1000), '0' + (first + 1)]
      .map(SPOOL_STAGING_UNTIL => ({ SPOOL_STAGING_UNTIL })),
    { GITHUB_CLIENT_SECRET: ' ' }, { GITHUB_CLIENT_ID: '' }, { SESSION_SECRET: 'short' },
    { DATABASE_URL: 'unused' }, { SPOOL_TEST_STORE: 'memory' }, { STRIPE_SECRET_KEY: 'unused' },
  ]) {
    const f = fixture()
    Object.assign(f.env, changes)
    let seen = false
    f.options.verifyIngress = () => { seen = true }
    await closed(await f.ask(start))
    assert.equal(seen, false)
    assert.deepEqual(f.events, [])
  }
  for (const ms of [NaN, Infinity, -1, 0, '1']) {
    const f = fixture()
    f.clock.ms = ms
    await closed(await f.ask('/account'))
  }
})

test('a request needs its own protected, canonical deployment and unambiguous client address', async () => {
  const f = fixture()
  const headers = { host: 'pilot.example.invalid', 'x-vercel-forwarded-for': '192.0.2.1', 'x-forwarded-proto': 'https' }
  await closed(await f.handle(new Request(origin + '/account', { headers })), 404)
  for (const changes of [
    { request: new Request(origin + start) }, { protected: false }, { protected: 'true' },
    { environment: 'production' }, { projectId: 'unrelated' }, { method: 'POST' }, { target: '/rewritten' },
    { origin: 'https://elsewhere.example.invalid' }, { deploymentOrigin: 'https://canonical.example.invalid' },
    ...[undefined, '', 'not-an-ip', '192.0.2.1, 192.0.2.2', '::1%zone', ' 192.0.2.1'].map(clientIp => ({ clientIp })),
  ]) {
    await closed(await f.ask(start, { headers }, changes), 404)
  }
  await closed(await f.ask('/account', { headers: { host: 'spoolsf.com' } }), 404)
  f.options.verifyIngress = async () => { throw new Error('private detail') }
  await closed(await f.ask('/account'))
  assert.deepEqual(f.events, [])
  assert.deepEqual(f.calls, [])
})

test('only the account page and exact browser routes pass through', async () => {
  const f = fixture()
  for (const path of ['/', '/account/', '/account.html', '/account.js', '/account/device', '/account?next=/',
    '/email-code.html', '/delivery.mjs', '/api/auth/google', '/api/auth/google/callback', '/api/auth/mfa',
    '/pricing', '/site/lib/staging.mjs', '/api/auth/device/start', '/api/billing/checkout', '/api/billing/webhook',
    '/api/cloud/device', '/api/cloud/writer', '/api/cloud/link', '/api/cloud/lease', '/api/cloud/connect',
    '/api/account/entitlements', session + '?plan=cloud', start + '?next=/pricing', '/other/../account',
    '/api/%61ccount', callback + '?state=a&state=b', callback + '?code=a&error=b',
  ]) await closed(await f.ask(path), 404)
  for (const path of ['/api/auth/email', '/api/auth/sms', '/api/auth/otp', '/api/auth/verify', '/api/auth/mfa']) {
    await closed(await f.ask(path, { method: 'POST' }), 404)
  }
  await closed(await f.ask(start, { method: 'POST' }), 405)
  await closed(await f.ask(signout), 405)
  for (const path of ['/account', session, account, start]) {
    await closed(await f.ask(path, { headers: { authorization: 'Bearer synthetic' } }), 401)
  }
  await closed(await f.ask(account, { headers: { cookie: 'spool_session=a; spool_session=b' } }), 400)
  assert.deepEqual(f.events, [])
  assert.deepEqual(f.calls, [])
  const page = await f.ask('/account')
  safe(page)
  assert.equal(page.status, 200)
  const html = await page.text()
  assert.match(html, /Sign in with GitHub/)
  assert.doesNotMatch(html, /pricing|billing|factory|\/device|synthetic|github_id|spoolsf\.com|https?:\/\//i)
  assert.deepEqual(f.events, ['ready'])
})

test('no general-purpose, incomplete, unavailable or unscoped store can serve the page', async () => {
  for (const replace of [
    f => f.records, f => ({ ...f.store, query() {} }), f => ({ ...f.store, ready: () => false }),
    f => ({ ...f.store, ready: () => undefined }), f => ({ ...f.store, ready: () => { throw new Error('private detail') } }),
    ...Object.keys(fixture().store).map(key => f => ({ ...f.store, [key]: undefined })),
  ]) {
    const f = fixture()
    f.options.store = replace(f)
    await closed(await f.ask('/account'))
    await closed(await f.ask(start))
    assert.deepEqual(f.calls, [])
    assert.deepEqual(f.events, [])
  }
  const f = fixture()
  f.store.hitLimit = () => NaN
  await closed(await f.ask(start))
  assert.deepEqual(f.events, ['ready'])
})

test('forwarding headers do not change the trusted rate-limit bucket', async () => {
  const f = fixture()
  for (let i = 1; i <= 21; i++) {
    const ip = '198.51.100.' + i
    const reply = await f.ask(start, { headers: { 'x-vercel-forwarded-for': ip, 'x-forwarded-for': ip } },
      { clientIp: i % 2 ? '::ffff:192.0.2.1' : '192.0.2.1' })
    assert.equal(reply.status, i > 20 ? 429 : 303)
    if (i > 20) assert.ok(Number(reply.headers.get('retry-after')) > 0)
  }
  assert.deepEqual(f.calls, [])
})

test('the invitation caps session life, projects only the login and keeps sign-out local', async () => {
  const f = fixture()
  const finish = await f.begin()
  const done = await finish()
  safe(done)
  const cookie = pair(done, 'spool_session')
  assert.ok(cookie)
  const set = done.headers.getSetCookie()
  assert.equal(set.length, 2)
  assert.match(set[0], /Path=\/; HttpOnly; Secure; SameSite=Lax; Max-Age=90$/)
  assert.doesNotMatch(set[0], /Domain=/i)
  assert.match(set[1], /^spool_oauth=.*Max-Age=0$/)
  assert.equal(pair(await finish(), 'spool_session'), undefined)
  assert.equal(f.calls.length, 2)
  const headers = { cookie: 'unrelated=irrelevant; ' + cookie }
  const view = { user: { login: 'invited' }, until: first + 90 }
  const read = await f.ask(account, { headers })
  safe(read)
  const { csrf, ...result } = await read.json()
  assert.ok(csrf)
  assert.deepEqual(result, view)
  assert.deepEqual(await (await f.ask(session, { headers })).json(), view)
  const user = await f.records.userByGithub('42')
  assert.equal(await f.records.entitlement(user.user_id), null)
  assert.deepEqual(await f.records.factories(user.user_id), [])
  await closed(await f.ask(signout, post(cookie, { csrf }, 'https://spoolsf.com')), 403)
  await closed(await f.ask(signout, post(cookie, { csrf: 'wrong' })), 403)
  await closed(await f.ask(signout, post(cookie, { csrf, everywhere: true })), 403)
  await closed(await f.ask(signout, post(cookie, { csrf: 'x'.repeat(4096) })), 413)
  assert.equal((await f.ask(session, { headers })).status, 200)
  const signedOut = await f.ask(signout, post(cookie, { csrf }))
  assert.equal(signedOut.status, 200)
  assert.match(signedOut.headers.get('set-cookie'), /^spool_session=.*Max-Age=0$/)
  await closed(await f.ask(account, { headers }), 401)
})

test('a different identity, a canceled sign-in or a failed verification writes no user or session', async () => {
  for (const reason of ['other', 'canceled', 'failed']) {
    const f = fixture()
    const finish = await f.begin()
    if (reason === 'other') f.person.id = 43
    if (reason === 'failed') f.options.fetcher = async () => { throw new Error('private detail') }
    const done = reason === 'canceled' ? await finish('error=access_denied') : await finish()
    assert.equal(done.headers.get('location'), origin + '/account?error=' + (reason === 'canceled' ? 'canceled' : 'signin'))
    assert.equal(pair(done, 'spool_session'), undefined)
    assert.ok(!f.events.some(name => ['userByGithub', 'upsertUser', 'createSession'].includes(name)))
  }
})

test('only an unexpired, single-use state for this account page reaches the exchange', async () => {
  for (const change of [{ state: 'other' }, { next: '/pricing' }, { expires_at: first }, { expires_at: first + 91 }]) {
    const f = fixture()
    const save = f.store.saveOauth, take = f.store.takeOauth
    let expiry
    f.store.saveOauth = row => { expiry = row.expires_at; return save(row) }
    f.store.takeOauth = async (...args) => ({ ...await take(...args), ...change })
    const finish = await f.begin()
    assert.equal(expiry, first + 90)
    const done = await finish()
    assert.equal(done.headers.get('location'), origin + '/account?error=csrf')
    assert.equal(pair(done, 'spool_session'), undefined)
    assert.deepEqual(f.calls, [])
  }
})

test('withdrawal before a profile read stops the transport and prevents all account writes', async () => {
  const f = fixture()
  const exchange = f.options.fetcher
  f.options.fetcher = async (...args) => {
    const reply = await exchange(...args)
    delete f.env.SPOOL_STAGING_ORIGIN
    return reply
  }
  await closed(await (await f.begin())())
  assert.equal(f.calls.length, 1)
  assert.deepEqual(f.events, ['ready', 'hitLimit', 'saveOauth', 'ready', 'hitLimit', 'takeOauth'])
})

test('existing sessions still need the invited owner, correct hash and an unexpired scope', async () => {
  for (const what of ['other', 'wrong hash', 'expired', 'long', 'lookup failed']) {
    const f = fixture()
    const headers = await f.signIn()
    const original = f.store.sessionByHash
    f.store.sessionByHash = async (...args) => {
      const row = await original(...args)
      if (what === 'wrong hash') return { ...row, session_hash: 'different' }
      if (what === 'expired') return { ...row, expires_at: first }
      if (what === 'long') return { ...row, expires_at: first + 91 }
      return row
    }
    if (what === 'other') f.store.userById = id => ({ user_id: id, github_id: '43', login: 'other' })
    if (what === 'lookup failed') f.store.userById = () => { throw new Error('private detail') }
    for (const path of [account, session]) await closed(await f.ask(path, { headers }), what === 'lookup failed' ? 503 : 401)
  }
})

test('withdrawal during readiness, issuance or a user read withholds the result', async () => {
  const f = fixture()
  f.store.ready = () => { f.clock.ms += 90_000; return true }
  await closed(await f.ask('/account'))
  for (const change of [
    f => { f.env.VERCEL_ENV = 'production' }, f => { delete f.env.SPOOL_STAGING_GITHUB_ID },
    f => { f.env.SESSION_SECRET = 'z'.repeat(40) }, f => { f.clock.ms += 90_000 },
    f => { Object.defineProperty(f.clock, 'ms', { get() { throw new Error('private detail') } }) },
  ]) {
    const f = fixture()
    const finish = await f.begin()
    let issued
    f.store.createSession = async row => {
      issued = row
      await f.records.createSession(row)
      change(f)
    }
    await closed(await finish())
    assert.ok(issued)
    assert.equal(await f.records.sessionByHash(issued.session_hash, first * 1000), null)
    const g = fixture()
    const headers = await g.signIn()
    g.store.userById = async id => { change(g); return g.records.userById(id) }
    await closed(await g.ask(account, { headers }))
  }
})

test('the exclusive deadline applies even if the store still has a session', async () => {
  const f = fixture()
  const headers = await f.signIn()
  const hash = sha256(headers.cookie.split('=')[1])
  assert.ok(await f.records.sessionByHash(hash, f.clock.ms))
  f.clock.ms += 89_999
  assert.equal((await f.ask(account, { headers })).status, 200)
  f.clock.ms++
  const before = f.events.length
  for (const path of ['/account', start, account, session]) await closed(await f.ask(path, { headers }))
  assert.equal(f.events.length, before)
})

// Exercise HTTP framing on a temporary loopback socket. Only the fixture simulates upstream TLS.
test('loopback HTTP preserves separate cookies, the callback, account and sign-out', async t => {
  const f = fixture()
  const server = createServer(async (req, res) => {
    const body = req.method === 'POST' ? req : undefined
    const reply = await f.ask(req.url, { headers: req.headers, method: req.method, body, duplex: 'half' })
    for (const [key, value] of reply.headers) if (key !== 'set-cookie') res.setHeader(key, value)
    const cookies = reply.headers.getSetCookie()
    if (cookies.length) res.setHeader('set-cookie', cookies)
    res.writeHead(reply.status)
    res.end(await reply.text())
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise(resolve => server.close(resolve)))
  function get(path, headers = {}, body) {
    return new Promise((resolve, reject) => {
      const req = httpRequest({
        hostname: '127.0.0.1', port: server.address().port, path, method: body ? 'POST' : 'GET',
        headers: { host: new URL(origin).host, ...headers }, agent: false,
      }, async response => {
        let text = ''
        for await (const part of response) text += part
        resolve({ status: response.statusCode, headers: response.headers, text })
      })
      req.on('error', reject)
      req.end(body)
    })
  }
  assert.equal((await get('/account', { host: 'spoolsf.com' })).status, 404)
  assert.equal((await get('/account')).status, 200)
  assert.equal((await get('/api/cloud/lease')).status, 404)
  const started = await get(start)
  assert.equal(started.status, 303)
  const state = new URL(started.headers.location).searchParams.get('state')
  const oauth = started.headers['set-cookie'][0].split(';')[0]
  const done = await get(callback + '?code=synthetic&state=' + state, { cookie: oauth })
  assert.equal(done.status, 303)
  assert.equal(done.headers.location, origin + '/account')
  assert.equal(done.headers['set-cookie'].length, 2)
  const cookie = done.headers['set-cookie'][0].split(';')[0]
  const read = await get(account, { cookie })
  assert.equal(read.status, 200)
  const { csrf, user } = JSON.parse(read.text)
  assert.equal(user.login, 'invited')
  const leave = post(cookie, { csrf })
  assert.equal((await get(signout, leave.headers, leave.body)).status, 200)
  assert.equal((await get(session, { cookie })).status, 401)
  assert.equal(f.calls.length, 2)
})

test('a matching email cannot transfer an invitation, and a renamed profile keeps its Spool account', async () => {
  const f = fixture()
  f.person.email = 'invited@example.invalid'
  const firstBrowser = await f.signIn()
  const before = await f.records.userByGithub('42')
  const id = before.user_id
  assert.ok(id)
  assert.equal(Object.hasOwn(before, 'email'), false)

  // Seed only the backing fixture. These rows are outside the preview store's permissions.
  await f.records.saveEntitlement({ user_id: id, plan: 'pro', status: 'active', stripe_customer_id: 'synthetic-customer' })
  const installation = { user_id: id, installation_id: 'computer', token_hash: sha256('synthetic-device') }
  const factory = { user_id: id, factory_id: 'host' }
  const grant = { user_id: id, grant_id: 'connection' }
  await f.records.saveInstallation(installation)
  await f.records.addFactory(factory)
  await f.records.saveGrant(grant)

  // Keep the same login and email but change the provider subject.
  f.person.id = 43
  const refused = await (await f.begin())()
  assert.equal(refused.headers.get('location'), origin + '/account?error=signin')
  assert.equal(pair(refused, 'spool_session'), undefined)
  assert.equal(await f.records.userByGithub('43'), null)
  assert.deepEqual(await f.records.userById(id), before)

  Object.assign(f.person, { id: 42, login: 'renamed', email: 'changed@example.invalid' })
  const secondBrowser = await f.signIn()
  assert.equal((await f.records.userByGithub('42')).user_id, id)
  for (const headers of [firstBrowser, secondBrowser]) {
    const reply = await f.ask(session, { headers })
    assert.deepEqual(await reply.json(), { user: { login: 'renamed' }, until: first + 90 })
  }
  const { csrf } = await (await f.ask(account, { headers: secondBrowser })).json()
  assert.equal((await f.ask(signout, post(secondBrowser.cookie, { csrf }))).status, 200)
  await closed(await f.ask(session, { headers: secondBrowser }), 401)
  assert.equal((await f.ask(session, { headers: firstBrowser })).status, 200)
  const plan = await f.records.entitlementByCustomer('synthetic-customer')
  assert.equal(plan.user_id, id)
  assert.equal(plan.plan, 'pro')
  assert.deepEqual(await f.records.installationByToken(installation.token_hash), installation)
  assert.deepEqual(await f.records.factories(id), [factory])
  assert.deepEqual(await f.records.grants(id), [grant])
})

// No transport is installed in the preview. This stand-in records the exact
// signInWithOtp arguments, without generating a code or issuing a session.
test('email and SMS request one managed code without creating a user or revealing a delivery result', async () => {
  const captchaToken = 'synthetic-check'
  const email = 'reader@example.invalid', phone = '+12025550124'
  const options = { shouldCreateUser: false, captchaToken }
  for (const [method, destination, expected] of [
    ['email', email, { email, options }], ['sms', phone, { phone, options: { ...options, channel: 'sms' } }],
  ]) {
    const input = { method, destination, captchaToken, shouldCreateUser: true, channel: 'whatsapp' }
    const deliveries = []
    const view = await requestCode(input, async request => {
      deliveries.push(request)
      return { data: { messageId: 'private detail', user: null, session: null }, error: null }
    })
    assert.deepEqual(deliveries, [expected])
    assert.equal(view.step, 'code')
    assert.match(view.message, method === 'email' ? /inbox/ : /text message/)
    assert.doesNotMatch(JSON.stringify(view), /private detail|synthetic|reader@|1202555/)
    for (const code of ['user_not_found', 'signup_disabled', 'otp_disabled', 'over_email_send_rate_limit',
      'over_sms_send_rate_limit', 'sms_send_failed']) {
      const reply = async () => ({ error: { code, message: 'private detail' } })
      assert.deepEqual(await requestCode(input, reply), view)
    }
  }
})

test('a provider outage or failed check cannot start another delivery or disclose provider details', async () => {
  let calls = 0
  const send = async () => { calls++; throw new Error('private detail') }
  const input = { method: 'email', destination: 'reader@example.invalid', captchaToken: 'synthetic-check' }
  for (const change of [
    { method: 'google' }, { method: 'totp' }, { method: 'github' }, { method: 'sms' },
    { captchaToken: '' }, { destination: '' }, { destination: 'two words' }, { destination: null },
  ]) {
    assert.equal((await requestCode({ ...input, ...change }, send)).step, 'retry')
  }
  assert.equal(calls, 0)
  assert.equal((await requestCode(input)).step, 'retry')
  const failed = await requestCode(input, send)
  assert.equal(calls, 1)
  assert.equal(failed.step, 'retry')
  assert.doesNotMatch(failed.message, /private detail/)
  const outage = { name: 'AuthRetryableFetchError', status: 503, message: 'private detail' }
  for (const result of [null, {}, { error: {} }, { error: outage }]) {
    assert.deepEqual(await requestCode(input, async () => result), failed)
  }
  for (const [code, step] of [['captcha_failed', 'retry'], ['over_request_rate_limit', 'wait']]) {
    const result = await requestCode(input, async () => ({ error: { code, message: 'private detail' } }))
    assert.equal(result.step, step)
    assert.doesNotMatch(result.message, /private detail/)
  }
})

const emailPath = '/api/auth/email'

test('only the offline fixture can start an email trial for the invited GitHub browser', async () => {
  const f = fixture({ ...simulatedEmail(), emailAuth: () => assert.fail('opening the form must not contact the provider') })
  const headers = await f.signIn()
  const form = await f.ask(emailPath, { headers })
  assert.equal(form.status, 200)
  assert.match(await form.text(), /Link a test email/)
  await closed(await fixture().ask(emailPath, { headers }), 404)
  // An explicit ingress proof goes to the unchanged preview even in this harness.
  await closed(await f.ask(emailPath, { headers }, {}), 404)
  await closed(await f.ask(emailPath + '?next=/account', { headers }), 404)
})

const trialCookie = '__Host-spool_email_trial'
async function emailBrowser(provider = simulatedEmail()) {
  const f = fixture(provider)
  let browser, marker, nonce
  async function signIn() { browser = (await f.signIn()).cookie }
  await signIn()
  const cookies = () => [browser, marker].filter(Boolean).join('; ')
  function update(response) {
    const value = pair(response, trialCookie)
    if (value) marker = value.endsWith('=') ? null : value
    assert.equal(pair(response, 'spool_session'), undefined)
    assert.match(response.headers.get('cache-control'), /no-store/)
  }
  async function page() {
    const response = await f.ask(emailPath, { headers: { cookie: cookies() } })
    update(response)
    assert.equal(response.status, 200)
    const html = await response.text()
    nonce = html.match(/name="attempt" value="([^"]+)"/)?.[1]
    return html
  }
  const input = (step, code) => ({
    method: 'POST', headers: { origin, cookie: cookies(), 'content-type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ attempt: nonce, step, ...(code ? { code } : {}) }).toString(),
  })
  async function submit(step, code) {
    const response = await f.ask(emailPath, input(step, code))
    update(response)
    if (response.status !== 303) return response.text()
    assert.equal(response.headers.get('location'), origin + emailPath)
    return page()
  }
  async function begin() {
    assert.match(await page(), /Link a test email/)
    assert.match(await submit('add'), /Email code/)
  }
  async function verify() {
    assert.match(await submit('email', '012345'), /Authenticator code/)
    return submit('totp', '065432')
  }
  async function leave() {
    const { csrf } = await (await f.ask(account, { headers: { cookie: browser } })).json()
    assert.equal((await f.ask(signout, post(browser, { csrf }))).status, 200)
    browser = null
  }
  return { f, provider, cookies, page, input, submit, begin, verify, leave, signIn }
}

test('the trial consumes one exact form per browser and never treats email verification as sign-in', async () => {
  const { f, provider, page, submit, input, leave } = await emailBrowser()
  await page()
  const start = input('add')
  for (const extra of [
    { headers: { ...start.headers, origin: 'null' } },
    { headers: { ...start.headers, origin: 'https://other.example.invalid' } },
    { headers: { ...start.headers, cookie: '' } },
    { headers: { ...start.headers, cookie: start.headers.cookie + '; ' + trialCookie + '=other' } },
    { headers: { ...start.headers, authorization: 'Bearer test' } },
    { body: start.body + '&subject=test-subject' }, { body: start.body + '&step=add' },
    { body: 'step=add&attempt=old' }, { body: input('confirm').body },
  ]) assert.ok([400, 403].includes((await f.ask(emailPath, { ...start, ...extra })).status))
  assert.deepEqual(provider.calls, [])
  assert.match(await submit('add'), /Email code/)
  assert.equal((await f.ask(emailPath, start)).status, 403)
  assert.equal((await f.ask(emailPath, input('email', '12345'))).status, 400)
  assert.match(await submit('email', '012345'), /Authenticator code/)
  assert.deepEqual(provider.calls, ['send', 'email', 'claims', 'user', 'challenge'])
  assert.equal((await f.ask(emailPath, input('confirm'))).status, 400)
  assert.match(await submit('totp', '065432'), /Confirm the link/)
  const confirm = input('confirm')
  await submit('cancel')
  assert.equal((await f.ask(emailPath, confirm)).status, 403)
  assert.equal(provider.calls.at(-1), 'out-local')
  await leave()
  // The canceled form has no link. A separate unsigned browser still needs GitHub.
  const guest = await f.ask(emailPath)
  assert.equal(guest.status, 200)
  assert.match(await guest.text(), /Start with GitHub/)
})

test('unverified email, mixed identities, missing factors and invalid first proofs stay closed', async () => {
  for (const change of [
    p => { p.person.email_confirmed_at = null }, p => { p.person.email = 'different@example.invalid' },
    p => { p.person.identities = [] }, p => { p.person.identities[0].user_id = 'other' },
    p => { p.person.identities.push({ provider: 'google', user_id: p.person.id }) },
    p => { p.person.identities[0].provider = 'google' }, p => { p.person.identities[0].identity_id = '' },
    p => { p.person.factors = [] }, p => { p.person.factors[0].status = 'unverified' },
    p => { p.person.factors[0].factor_type = 'phone' }, p => { p.before.iss = 'https://other.example.invalid' },
    p => { p.before.exp = first }, p => { p.before.aud = 'other' }, p => { p.before.sub = 'another' },
    p => { p.before.amr = [{ method: 'oauth', timestamp: first }] },
    p => { p.client.getClaims = () => { throw new Error('private detail') } },
  ]) {
    const t = await emailBrowser()
    await t.begin()
    change(t.provider)
    const html = await t.submit('email', '012345')
    assert.match(html, /Start again/)
    assert.doesNotMatch(html, /private detail|test-subject|test-session|Confirm the link|Authenticator code/)
    assert.equal(t.provider.calls.includes('challenge'), false)
    assert.equal(t.provider.calls.at(-1), 'out-local')
  }
})

test('a second proof needs a current TOTP challenge on the same subject, session and factor', async () => {
  for (const change of [
    p => { p.after.aal = 'aal1' }, p => { p.after.session_id = 'different' },
    p => { p.after.sub = p.person.id = p.person.identities[0].user_id = 'other' },
    p => { p.person.identities[0].identity_id = 'different' },
    p => { p.person.factors[0].id = 'other' },
    p => { p.after.amr[1].method = 'phone' }, p => { p.after.amr[1].timestamp = first - 10 },
    p => { p.client.mfa.verify = () => ({ error: null, data: {} }) },
    (p, f) => { f.clock.ms += 45000 },
  ]) {
    const t = await emailBrowser()
    await t.begin()
    await t.submit('email', '012345')
    change(t.provider, t.f)
    const html = await t.submit('totp', '065432')
    assert.match(html, /Start again/)
    assert.doesNotMatch(html, /Confirm the link|Test sign-in complete/)
    assert.equal(t.provider.calls.at(-1), 'out-local')
  }
})

test('the trial checks confirmed identity again on later sign-in and never changes the Spool owner', async () => {
  const t = await emailBrowser(), { f, provider } = t
  const { user_id } = await f.records.userByGithub('42')
  await f.records.saveInstallation({ user_id, installation_id: 'existing', token_hash: 'test-device' })
  await f.records.saveEntitlement({ user_id, plan: 'pro', status: 'active' })
  await f.records.addFactory({ user_id, factory_id: 'existing' })
  await f.records.saveGrant({ user_id, grant_id: 'existing' })
  await t.begin()
  await t.verify()
  assert.match(await t.submit('confirm'), /Test email linked/)
  await t.leave()
  f.events.length = 0
  for (const id of ['replacement', 'test-identity']) {
    provider.person.identities[0].identity_id = id
    assert.match(await t.page(), /Sign in with email/)
    await t.submit('enter')
    if (id === 'replacement') {
      assert.match(await t.submit('email', '012345'), /Start again/)
      assert.equal(provider.calls.at(-1), 'out-local')
    } else assert.match(await t.verify(), /Test sign-in complete/)
  }
  const headers = { cookie: t.cookies() }
  for (const path of [account, session]) assert.equal((await f.ask(path, { headers })).status, 401)
  for (const path of ['/api/cloud/device', '/api/cloud/link', '/api/cloud/grants', '/api/billing/checkout']) {
    await closed(await f.ask(path, { headers, method: 'POST' }), 404)
  }
  assert.equal((await f.records.userByGithub('42')).user_id, user_id)
  assert.equal((await f.records.installationByToken('test-device')).user_id, user_id)
  assert.equal((await f.records.entitlement(user_id)).plan, 'pro')
  assert.deepEqual(await f.records.factories(user_id), [{ user_id, factory_id: 'existing' }])
  assert.deepEqual(await f.records.grants(user_id), [{ user_id, grant_id: 'existing' }])
  assert.equal(f.events.some(name => ['createSession', 'upsertUser', 'saveOauth'].includes(name)), false)
  f.clock.ms += 90000
  assert.equal((await f.ask(emailPath, { headers })).status, 403)
  assert.equal(provider.calls.at(-1), 'out-local')
})

test('provider errors and wrong codes disclose nothing and require a fresh trial', async () => {
  for (const bad of ['email', 'totp', 'confirm']) {
    const t = await emailBrowser()
    await t.begin()
    if (bad !== 'email') await t.submit('email', '012345')
    if (bad === 'confirm') {
      await t.submit('totp', '065432')
      t.provider.person.identities.push({ provider: 'google' })
    }
    const html = await t.submit(bad, bad === 'confirm' ? undefined : '000000')
    assert.match(html, /Start again/)
    assert.doesNotMatch(html, /private detail|000000|test-identity|Test sign-in complete|Test email linked/)
    await t.leave()
    assert.match(await t.page(), /Start with GitHub/)
  }
})

test('an in-flight trial cannot be submitted twice or complete after logout or withdrawal', async () => {
  for (const abandon of [t => t.leave(), t => { delete t.f.env.SPOOL_STAGING_GITHUB_ID }]) {
    const t = await emailBrowser()
    await t.begin()
    await t.submit('email', '012345')
    const started = Promise.withResolvers(), resume = Promise.withResolvers()
    const verify = t.provider.client.mfa.verify
    t.provider.client.mfa.verify = async input => { started.resolve(); await resume.promise; return verify(input) }
    const body = t.input('totp', '065432')
    const first = t.f.ask(emailPath, body)
    await started.promise
    assert.equal((await t.f.ask(emailPath, body)).status, 409)
    await abandon(t)
    resume.resolve()
    const result = await first
    assert.equal(result.status, 403)
    assert.equal(result.headers.get('location'), null)
    assert.equal(t.provider.calls.filter(call => call === 'totp').length, 1)
    assert.equal(t.provider.calls.at(-1), 'out-local')
  }
})

test('send errors and throttling never advance the form or disclose provider details', async () => {
  for (const limited of [true, false]) {
    const provider = simulatedEmail(), create = provider.emailAuth
    provider.emailAuth = () => {
      const client = create()
      client.signInWithOtp = () => ({ error: { message: 'private detail', code: limited ? 'over_request_rate_limit' : undefined } })
      return client
    }
    const t = await emailBrowser(provider)
    await t.page()
    const html = await t.submit('add')
    assert.match(html, limited ? /Try again later/ : /Check the details/)
    assert.doesNotMatch(html, /private detail|Email code|Authenticator code/)
    assert.deepEqual(provider.calls, ['out-local'])
  }
})

test('confirmation requires provider cleanup and a still signed-in owner after it finishes', async () => {
  for (const change of [() => ({ error: {} }), async t => { await t.leave(); return { error: null } }]) {
    const t = await emailBrowser()
    await t.begin()
    await t.verify()
    t.provider.client.signOut = () => change(t)
    const result = await t.f.ask(emailPath, t.input('confirm'))
    assert.equal(result.headers.get('location'), null)
    assert.match(pair(result, trialCookie), /=$/)
    const next = await t.f.ask(emailPath, { headers: { cookie: t.cookies() } })
    assert.match(await next.text(), /Link a test email|Start with GitHub/)
  }
})

test('a provider identity with the invited address still needs its own current grant', async () => {
  const p = simulatedEmail()
  const t = await emailBrowser(p)
  await t.begin()
  p.person.identities[0].identity_id = 'uninvited'
  assert.match(await t.submit('email', '012345'), /Start again/)
  assert.equal(p.calls.includes('challenge'), false)
  assert.equal(p.calls.at(-1), 'out-local')
})

test('linking requires a recent owner sign-in even when the browser session is still valid', async () => {
  const t = await emailBrowser()
  t.f.clock.ms += 30000
  const html = await t.page()
  assert.match(html, /Sign in again with GitHub/)
  assert.doesNotMatch(html, /Request test code/)
  assert.equal((await t.f.ask(account, { headers: { cookie: t.cookies() } })).status, 200)
  assert.deepEqual(t.provider.calls, [])
})

test('an injected Auth client alone cannot authorize an invitation', async () => {
  const { emailAuth, calls } = simulatedEmail()
  const f = fixture({ emailAuth })
  const headers = await f.signIn()
  assert.equal((await f.ask(emailPath, { headers })).status, 403)
  assert.deepEqual(calls, [])
})

async function linkedEmail() {
  const t = await emailBrowser()
  await t.begin()
  assert.match(await t.verify(), /Confirm the link/)
  assert.match(await t.submit('confirm'), /Test email linked/)
  return t
}

test('a fresh owner can pause a linked email without the lost authenticator', async () => {
  const t = await linkedEmail(), { f, provider } = t
  assert.doesNotMatch(await t.page(), /Pause email sign-in\?/)
  const calls = [...provider.calls]
  await t.leave()
  await t.signIn()
  assert.match(await t.page(), /Pause email sign-in\?/)
  const old = t.input('pause')
  assert.match(await t.submit('cancel'), /Check canceled/)
  assert.equal((await f.ask(emailPath, old)).status, 403)
  assert.match(await t.page(), /Pause email sign-in\?/)
  assert.match(await t.submit('pause'), /Email sign-in paused/)
  assert.equal((await f.ask(account, { headers: { cookie: t.cookies() } })).status, 200)
  await t.leave()
  assert.match(await t.page(), /Start with GitHub/)
  assert.deepEqual(provider.calls, calls)
})

test('recovery requires an independent replacement for the same principal, fresh GitHub and both codes', async () => {
  const t = await linkedEmail(), { f, provider } = t
  const previous = provider.emailInvite, replacement = { ...previous, factorId: 'backup' }
  assert.equal(f.approveReplacement(replacement), false)
  assert.equal(f.withdrawEmail(), true)
  assert.equal(f.withdrawEmail(), false)
  for (const change of [
    { githubId: '43' }, { issuer: 'other' }, { provider: 'google' }, { subject: 'other' },
    { email: 'other@example.invalid' }, { identityId: 'different' }, { factorId: previous.factorId },
    { factorId: '' }, { factorId: ' test-factor ' }, { linked: true },
  ]) assert.equal(f.approveReplacement({ ...replacement, ...change }), false)
  assert.equal(f.approveReplacement(replacement), true)
  assert.equal(f.approveReplacement(replacement), false)
  assert.match(await t.page(), /Sign in again with GitHub/)
  await t.leave()
  assert.match(await t.page(), /Start with GitHub/)
  await t.signIn()
  assert.match(await t.page(), /Restore email sign-in/)
  assert.match(await t.submit('recover'), /Email code/)
  assert.match(await t.submit('email', '012345'), /Start again/)
  provider.person.factors[0].id = replacement.factorId
  await t.page()
  await t.submit('recover')
  assert.match(await t.verify(), /Confirm recovery/)
  const confirm = t.input('restore')
  assert.equal((await f.ask(emailPath, t.input('confirm'))).status, 400)
  assert.match(await t.submit('restore'), /Test email linked/)
  assert.equal((await f.ask(emailPath, confirm)).status, 403)
  await t.leave()
  assert.match(await t.page(), /Sign in with email/)
  await t.submit('enter')
  assert.match(await t.verify(), /Test sign-in complete/)
  assert.equal(f.withdrawEmail(), true)
  assert.equal(f.approveReplacement(previous), false)
  const stale = await f.ask(emailPath, { headers: { cookie: t.cookies() } })
  assert.equal(stale.status, 403)
  assert.match(pair(stale, trialCookie), /=$/)
})

test('a valid second factor cannot finish after withdrawal during verification or sign-out', async () => {
  for (const late of [false, true]) {
    const t = await linkedEmail(), { f, provider } = t
    await t.leave()
    await t.page()
    await t.submit('enter')
    await t.submit('email', '012345')
    const client = provider.client
    const original = late ? client.signOut : client.getUser
    const stop = input => {
      const result = original(input)
      assert.equal(f.withdrawEmail(), true)
      return result
    }
    if (late) client.signOut = stop
    else client.getUser = stop
    const response = await f.ask(emailPath, t.input('totp', '065432'))
    assert.equal(response.headers.get('location'), null)
    assert.doesNotMatch(await response.text(), /Test sign-in complete/)
    assert.match(pair(response, trialCookie), /=$/)
    assert.equal(provider.calls.at(-1), 'out-local')
    assert.match(await t.page(), /Start with GitHub/)
  }
})

test('a later GitHub callback supersedes an old form even for the same owner', async () => {
  const t = await emailBrowser()
  await t.begin()
  await t.verify()
  const old = t.input('confirm')
  const next = await t.f.signIn()
  const page = await t.f.ask(emailPath, { headers: next })
  assert.equal(page.status, 200)
  assert.match(await page.text(), /Link a test email/)
  assert.equal((await t.f.ask(emailPath, old)).status, 403)
  assert.equal(t.provider.calls.at(-1), 'out-local')
})

test('an old OAuth start cannot become fresh by returning late or after a grant change', async () => {
  for (const changed of [false, true]) {
    const { f, provider } = await linkedEmail()
    const complete = await f.begin()
    if (changed) {
      assert.equal(f.withdrawEmail(), true)
      assert.equal(f.approveReplacement({ ...provider.emailInvite, factorId: 'backup' }), true)
    } else f.clock.ms += 30000
    const headers = { cookie: pair(await complete(), 'spool_session') }
    assert.equal((await f.ask(account, { headers })).status, 200)
    const html = await (await f.ask(emailPath, { headers })).text()
    assert.doesNotMatch(html, /name="attempt"/)
    assert.match(html, changed ? /Sign in again with GitHub/ : /Test email linked/)
  }
})

test('losing the current Spool owner or the invitation prevents recovery', async () => {
  const t = await linkedEmail()
  const { f, provider } = t
  await t.leave()
  const lookup = f.records.userByGithub
  f.records.userByGithub = async () => ({ ...await lookup('42'), user_id: 'different' })
  assert.equal((await f.ask(emailPath)).status, 403)
  f.records.userByGithub = lookup
  assert.ok(f.withdrawEmail())
  f.clock.ms += 90000
  assert.equal(f.approveReplacement({ ...provider.emailInvite, factorId: 'backup' }), false)
  assert.equal((await f.ask(emailPath)).status, 403)
})
