/** The pages of an account with their own script and the functions behind them, from a click to the answer. */
import assert from 'node:assert/strict'
import crypto from 'node:crypto'
import { readFileSync } from 'node:fs'
import { syncBuiltinESMExports } from 'node:module'
import test from 'node:test'
import { sha256 } from '../lib/cloud.mjs'
import { memoryStore } from '../lib/store.mjs'
import { handler as account } from './account.mjs'
import { handler as approve } from './auth/device/approve.mjs'
import { handler as poll } from './auth/device/poll.mjs'
import { handler as start } from './auth/device/start.mjs'
import { handler as signout } from './auth/signout.mjs'
import { handler as cap } from './billing/cap.mjs'
import { handler as checkout } from './billing/checkout.mjs'
import { handler as usage } from './billing/usage.mjs'
import { POST as revoke } from './cloud/connect/revoke.mjs'
import { handler as device } from './cloud/device.mjs'
import { GET as resources } from './cloud/resources.mjs'
import { useStore } from './cloud/state.mjs'
import { POST as unlink } from './cloud/unlink.mjs'

const origin = 'https://spoolsf.com', secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = {
  SESSION_SECRET: secret, SPOOL_TEST_STORE: 'memory', STRIPE_SECRET_KEY: 'sk_test', SPOOL_CLOUD_CHECKOUT: 'open',
  STRIPE_PRICE_PRO_MONTHLY: 'price_pro', STRIPE_PRICE_TEAM_MONTHLY: 'price_team',
}
const pricing = { defaultPlan: 'free', plans: [{ id: 'free', name: 'Free', quotas: { factories: 1 } }] }
const script = new (Object.getPrototypeOf(async function () {}).constructor)('document', 'location', 'fetch', 'history', 'setTimeout', readFileSync(new URL('../account.js', import.meta.url), 'utf8'))

/** A site with one person. */
async function world({ signedIn = true, broken = false, plans = pricing, more = {} } = {}) {
  process.env.SESSION_SECRET = secret
  const store = memoryStore()
  useStore(store)
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'octocat', name: 'Octo' })
  await store.createSession({ session_hash: sha256('cookie'), user_id: 'u1', expires_at: Math.floor(Date.now() / 1000) + 600 })
  if (broken) store.ready = async () => { throw new Error('no database') }
  const options = { env: { ...env, ...more }, store, pricing: plans, fetcher: () => assert.fail('nobody asks Stripe here') }
  const functions = {
    '/api/account': account(options), '/api/auth/device/approve': approve(options), '/api/auth/device/start': start(options), '/api/auth/device/poll': poll(options),
    '/api/cloud/device': device, '/api/cloud/device/confirm': device, '/api/cloud/device/token': device,
    '/api/billing/usage': usage(options), '/api/billing/cap': cap(options), '/api/billing/checkout': checkout(options), '/api/auth/signout': signout(options), '/api/cloud/resources': resources, '/api/cloud/connect/revoke': revoke, '/api/cloud/unlink': unlink,
  }
  const call = (path, { headers = {}, ...rest } = {}) => functions[path.split('?')[0]](new Request(origin + path, {
    headers: { 'x-vercel-forwarded-for': '203.0.113.8', ...(rest.method ? { origin } : {}), ...(signedIn ? { cookie: 'spool_session=cookie' } : {}), ...headers },
    ...(rest.method ? { method: rest.method, body: rest.body } : {}),
  }))
  return { store, post: async (path, body = {}) => (await call(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) })).json(), call }
}

/** The page as its script sees it. It has the elements of its file, and no others. */
async function open(path, call, search = '', wait = setTimeout) {
  const html = readFileSync(new URL(`..${path.replace(/\/(?=[^/]+$)/, (slash, at) => at ? '-' : slash)}.html`, import.meta.url), 'utf8')
  const element = (tag = '') => ({
    hidden: / hidden\b/.test(tag), textContent: '', value: '', href: '', kids: [], on: {},
    append(...kids) { this.kids.push(...kids) }, replaceChildren(...kids) { this.kids = kids },
    addEventListener(what, act) { this.on[what] = act }, querySelector() { return this.link ??= element() },
  })
  const nodes = new Map([...html.matchAll(/<[^>]*\bid="([^"]+)"[^>]*>/g)].map(([tag, id]) => [id, element(tag)]))
  const document = { getElementById: id => nodes.get(id) ?? null, createElement: () => element() }
  let went = null, address = path + search
  await script(document, { origin, pathname: path, search, assign: to => { went = to } }, call, { replaceState: (state, title, to) => { address = to } }, wait)
  // The script starts its first question and does not wait for it.
  await new Promise(done => setTimeout(done, 20))
  return {
    $: id => nodes.get(id),
    at: () => went, address: () => address,
    async press(code) {
      nodes.get('device-code').value = code
      nodes.get('device-form').onsubmit({ preventDefault() {} })
      await new Promise(done => setTimeout(done, 20))
      return nodes.get('account-status').textContent
    },
  }
}

for (const [path, begin, codes] of [
  ['/cloud/device', '/api/cloud/device', '/api/cloud/device/token'],
  ['/account/device', '/api/auth/device/start'],
]) {
  test(`whoever is signed in allows a computer on ${path}`, async () => {
    const { store, post, call } = await world()
    const login = await post(begin)
    const page = await open(path, call)
    assert.equal(page.$('device-form').hidden, false)
    assert.equal(page.$('device-signin').hidden, true)
    // A code of nobody first.
    assert.match(await page.press('00000000'), /^That code is not waiting/)
    assert.equal((await store.deviceByUserCode(login.user_code, Date.now())).status, 'pending')
    assert.equal(await page.press(` ${login.user_code} `), 'The command line can finish signing in.')
    assert.equal((await store.deviceByUserCode(login.user_code, Date.now())).status, 'approved')
    if (codes) assert.ok((await post(codes, { device_code: login.device_code })).device_token)
  })

  test(`the code on ${path} is typed, and the page says first whose computer gets what`, async () => {
    const { post, call } = await world()
    const page = await open(path, call, '?user_code=' + (await post(begin)).user_code)
    assert.equal(page.$('device-form').hidden, false)
    assert.equal(page.$('device-code').value, '')
    const said = readFileSync(new URL(`..${path.replace(/\/(?=device$)/, '-')}.html`, import.meta.url), 'utf8').split('<button')[0]
    assert.match(said, /<p>[^<]*the computer that shows this code[^<]*only if you have just started the sign-in there yourself\.<\/p>/)
  })

  test(`whoever is not signed in can do so on ${path} and comes back`, async () => {
    const page = await open(path, (await world({ signedIn: false })).call)
    assert.equal(page.$('device-form').hidden, true)
    assert.equal(page.$('device-signin').hidden, false)
    assert.equal(page.$('device-signin').link.href, '/api/auth/github?next=' + encodeURIComponent(path))
  })

  test(`${path} asks nobody to sign in while the accounts are out of reach`, async () => {
    const page = await open(path, (await world({ broken: true })).call)
    assert.equal(page.$('device-form').hidden, true)
    assert.equal(page.$('device-signin').hidden, true)
    assert.equal(page.$('account-status').textContent, 'Sign-in is unavailable')
  })
}

test('a yes to one sign-in gives no key of the other', async () => {
  const { store, post } = await world()
  const ways = {
    account: { begin: '/api/auth/device/start', key: '/api/auth/device/poll', gives: 'token' },
    cloud: { begin: '/api/cloud/device', key: '/api/cloud/device/token', gives: 'device_token' },
  }
  for (const [way, other] of [['account', 'cloud'], ['cloud', 'account']]) {
    const login = await post(ways[way].begin)
    await store.approveDevice((await store.deviceByUserCode(login.user_code, Date.now())).device_hash, 'u1')
    for (const code of [login.device_code, `${way}:${login.device_code}`]) {
      assert.deepEqual(Object.keys(await post(ways[other].key, { device_code: code })), ['error'])
    }
    assert.ok((await post(ways[way].key, { device_code: login.device_code }))[ways[way].gives])
  }
})

test('the code of the other sign-in is shown the page where it belongs', async () => {
  const { store, post, call } = await world()
  const login = await post('/api/cloud/device')
  const page = await open('/account/device', call)
  assert.match(await page.press(login.user_code), /^That code is not waiting here\. The one from spool cloud login belongs on the page Allow this computer\./)
  assert.equal((await store.deviceByUserCode(login.user_code, Date.now())).status, 'pending')
  // The page has the way there, and only one of the two pages asks for the code of that command.
  const [other, right] = ['account', 'cloud'].map(name => readFileSync(new URL(`../${name}-device.html`, import.meta.url), 'utf8'))
  assert.match(other, /The one from <code>spool cloud login<\/code> belongs on <a href="\/cloud\/device">/)
  assert.match(right, /Enter the code from <code>spool cloud login<\/code>/)
})

test('no code has only digits, because that one would count on both pages', async t => {
  const { post } = await world()
  const { randomBytes } = crypto
  const draw = how => { crypto.randomBytes = how; syncBuiltinESMExports() }
  t.after(() => draw(randomBytes))
  // By chance one in 43 codes of `spool cloud login` was like that.
  for (const [path, size, digits] of [['/api/cloud/device', 4, 0x12], ['/api/auth/device/start', 8, 31]]) {
    let draws = 0
    draw(n => n === size && draws++ === 0 ? Buffer.alloc(n, digits) : randomBytes(n))
    assert.match((await post(path)).user_code, /[a-z]/i)
    assert.ok(draws > 1, path)
  }
})

test('a code is tried ten times a minute, and then the page says to wait', async () => {
  const page = await open('/cloud/device', (await world()).call)
  let said
  for (let n = 0; n < 11; n++) said = await page.press('00000000')
  assert.match(said, /^Too many tries/)
})

test('the account page shows who is signed in', async () => {
  const { store, call } = await world()
  await store.addFactory({ user_id: 'u1', factory_id: 'fac_1', pool_sha256: 'abc' })
  const page = await open('/account', call)
  assert.equal(page.$('account-login').textContent, 'octocat')
  assert.equal(page.$('account-user').hidden, false)
  assert.equal(page.$('account-guest').hidden, true)
  assert.deepEqual(page.$('account-factories').kids.map(kid => kid.textContent), ['fac_1'])
})

test('the first account request distinguishes a failed read from signing out', async () => {
  for (const [answer, message] of [
    [() => Promise.reject(new TypeError('no network')), 'Could not read your account. Reload this page to try again.'],
    [() => Response.json({ error: 'Sign-in is unavailable' }, { status: 503 }), 'Sign-in is unavailable'],
    [() => Response.json({ error: 'signed_out' }, { status: 401 }), ''],
  ]) {
    const calls = []
    const page = await open('/account', (path, options) => {
      calls.push([path, options.method ?? 'GET'])
      return answer()
    })
    assert.equal(page.$('account-status').textContent, message)
    assert.equal(page.$('account-user').hidden, true)
    assert.equal(page.$('account-guest').hidden, false)
    assert.equal(page.at(), null)
    assert.deepEqual(calls, [['/api/account', 'GET']])
  }
})

test('whoever is signed in ends a link, a connection and every sign-in from the account page', async () => {
  const { store, call } = await world()
  await store.addFactory({ user_id: 'u1', factory_id: 'fac_1', pool_sha256: 'abc' })
  await store.saveGrant({ user_id: 'u1', grant_id: 'gr_1', ciphertext: 'x', scope: 'plan.codex', name: 'My plan', kind: 'plan', provider: 'codex' })
  await store.saveInstallation({ user_id: 'u1', installation_id: 'lost', token_hash: 'h' })
  const page = await open('/account', call)
  const said = () => page.$('account-status').textContent
  const press = async button => { button.on.click(); await new Promise(done => setTimeout(done, 20)) }
  const row = list => [page.$(list).kids[0].textContent, page.$(list).kids[0].kids.at(-1)]

  // The first press only says what it ends.
  const [factory, unlink] = row('account-factories')
  assert.deepEqual([factory, unlink.textContent], ['fac_1', 'Unlink'])
  await press(unlink)
  assert.match(said(), /^This removes fac_1 .* Press the button again to do it\.$/)
  assert.equal((await store.factories('u1')).length, 1)
  await press(unlink)
  assert.equal(said(), 'fac_1 is not linked any more.')
  assert.deepEqual([await store.factories('u1'), row('account-factories')[0]], [[], 'None linked yet.'])

  assert.equal(page.$('account-connected').hidden, false)
  const [plan, takeBack] = row('account-connections')
  assert.equal(plan, 'My plan')
  await press(takeBack)
  assert.equal((await store.grants('u1')).length, 1)
  await press(takeBack)
  assert.deepEqual([await store.grants('u1'), page.$('account-connected').hidden], [[], true])

  const everywhere = page.$('account-leave').kids[1]
  assert.equal(everywhere.textContent, 'Sign out everywhere')
  await press(everywhere)
  assert.ok(await store.installationByToken('h'))
  await press(everywhere)
  assert.equal(await store.installationByToken('h'), null)
  assert.equal(page.at(), '/account')
})

test('the account page still shows the rest when the connections and the month do not answer', async () => {
  const { store, call } = await world({ plans: null })
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active', until_at: now() + week, interval: 'month' })
  const page = await open('/account', (path, options) => path === '/api/account' ? call(path, options) : Promise.reject(new TypeError('no network')))
  assert.equal(page.$('account-plan').textContent, 'Pro (active)')
  assert.deepEqual([page.$('account-connected').hidden, page.$('account-month').hidden], [true, true])
})

test('whoever has just paid is asked to buy nothing until the plan is there, and hears if it does not come', async t => {
  t.mock.timers.enable({ apis: ['Date'], now: Date.now() })
  const paid = { user_id: 'u1', plan: 'pro', status: 'active', interval: 'month', stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1' }
  // Somebody whose earlier plan has ended, and what the page showed each time that it waited.
  const back = async after => {
    const { store, call } = await world({ plans: { ...pricing, plans: [...pricing.plans, { id: 'pro', name: 'Pro', stripePriceId: 'price_pro', quotas: {} }] } })
    await store.saveEntitlement({ ...paid, plan: 'free', status: 'canceled', stripe_subscription_id: 'sub_0' })
    const seen = [], started = Date.now()
    let page
    const show = () => ({ said: page.$('account-status').textContent, buttons: page.$('account-upgrade').kids.map(kid => kid.textContent), notices: page.$('account-notices').hidden })
    const wait = (go, ms) => setImmediate(async () => {
      t.mock.timers.tick(ms)
      seen.push(page && show())
      if (seen.length === after) await store.saveEntitlement(paid)
      go()
    })
    page = await open('/account', call, '?checkout=success', wait)
    for (let turn = 0; turn < 5000 && Date.now() - started < 120_000 && page.address() !== '/account'; turn++) await new Promise(done => setImmediate(done))
    await new Promise(done => setTimeout(done, 20))
    return { page, seen: seen.filter(Boolean), took: Date.now() - started, now: show() }
  }
  const { page, seen, now } = await back(3)
  for (const { said, buttons, notices } of seen) {
    assert.match(said, /^Your payment is being confirmed\./)
    assert.deepEqual([buttons, notices], [[], true])
  }
  assert.deepEqual(now, { said: 'Your plan is Pro now.', buttons: ['Manage billing'], notices: false })
  assert.equal(page.$('account-plan').textContent, 'Pro (active)')

  const lost = await back(Infinity)
  assert.ok(lost.took >= 120_000 && lost.took < 130_000, String(lost.took))
  assert.match(lost.now.said, /^Your payment is not confirmed yet\. You need not pay again\./)
  assert.deepEqual(lost.now.buttons, [])
  // The next look at this page asks again.
  assert.equal(lost.page.address(), '/account?checkout=success')
})

test('whoever has linked more than a plan has room for hears what to unlink, or which plan has room', async () => {
  const { store, call } = await world({ plans: null })
  const link = async (from, to) => { for (let n = from; n <= to; n++) await store.addFactory({ user_id: 'u1', factory_id: 'fac_' + n, pool_sha256: 'x' }) }
  await link(1, 7)
  const page = await open('/account', call)
  const press = async label => {
    await page.$('account-upgrade').kids.find(({ textContent }) => textContent === label).on.click()
    return page.$('account-status').textContent
  }
  assert.equal(await press('Upgrade to Pro'), 'Pro has room for 5 linked factories, and you have 7. Unlink 2 under Factories, or choose Team, which has room for all of them.')
  await link(8, 21)
  assert.equal(await press('Upgrade to Team'), 'Team has room for 20 linked factories, and you have 21. Unlink 1 under Factories.')
  assert.equal(page.at(), null)
})

test('only whom the site names can buy a plan, and everybody else is shown where to ask', async () => {
  const sentence = readFileSync(new URL('../account.html', import.meta.url), 'utf8').match(/<p id="account-closed" hidden>(.*)<\/p>/)[1]
  assert.match(sentence, /cannot buy a plan yet\. <a href="\/contact\?topic=spool-cloud">/)
  // The person here has the GitHub user ID 1.
  for (const [setting, may] of [[undefined, false], ['', false], [' , ', false], ['11, 21', false], ['opened', false], ['open', true], ['11, 1', true]]) {
    const { store, call } = await world({ plans: null, more: { SPOOL_CLOUD_CHECKOUT: setting } })
    const look = async () => {
      const page = await open('/account', call), list = page.$('account-notices')
      return { closed: !page.$('account-closed').hidden, buttons: page.$('account-upgrade').kids.length > 0, notice: list.hidden ? '' : list.kids.map(kid => kid.textContent).join() }
    }
    const { closed, buttons, notice } = await look()
    assert.deepEqual([closed, buttons, /^Choose a plan/.test(notice)], [!may, may, may], String(setting))
    const { csrf, plans, onboarding } = await (await call('/api/account')).json()
    assert.equal(plans.some(plan => plan.paid || plan.checkout_available.month), may)
    assert.equal(/^Choose/.test(onboarding.explanation), may)
    // Nor does it help to ask without the page. In this test Stripe answers nobody.
    const answer = await call('/api/billing/checkout', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ plan: 'pro', csrf }) })
    assert.deepEqual([answer.status, (await answer.json()).error], may ? [503, 'Checkout is unavailable'] : [403, 'checkout_closed'])
    // Whoever had a plan is not told to choose another one.
    const had = { user_id: 'u1', plan: 'local', status: 'canceled', stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1' }
    await store.saveEntitlement(had)
    assert.equal((await look()).notice, may ? 'Your subscription has ended. Choose a plan to go on.' : 'Your subscription has ended.')
    // Nor is whoever got a plan without paying told to ask for one.
    await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active' })
    assert.deepEqual([(await look()).closed, (await look()).notice.slice(0, 16)], [false, 'Link the factory'])
    await store.saveEntitlement({ ...had, plan: 'pro', status: 'active', interval: 'month' })
    const page = await open('/account', call)
    assert.deepEqual([page.$('account-closed').hidden, page.$('account-upgrade').kids.map(kid => kid.textContent)], [true, ['Manage billing']])
  }
})

for (const path of ['/account', '/cloud/device', '/account/device']) test(`${path} says that it looks for the account, and asks nobody to sign in before the answer`, async t => {
  const deadline = new AbortController(), waits = []
  t.mock.method(AbortSignal, 'timeout', ms => { waits.push(ms); return deadline.signal })
  const page = await open(path, (to, { signal }) => new Promise((resolve, reject) => signal.addEventListener('abort', () => reject(signal.reason))))
  const look = () => ['account-guest', 'account-user', 'device-signin', 'device-form'].filter(id => page.$(id)?.hidden === false)
  assert.deepEqual([page.$('account-status').textContent, look()], ['Looking for your account…', []])
  assert.ok(waits.length === 1 && waits[0] <= 20_000, String(waits))
  deadline.abort()
  await new Promise(done => setTimeout(done, 20))
  assert.deepEqual([page.$('account-status').textContent, look()], ['Could not read your account. Reload this page to try again.', path === '/account' ? ['account-guest'] : []])

  for (const signedIn of [true, false]) {
    const page = await open(path, (await world({ signedIn })).call)
    assert.equal(page.$('account-status').textContent, '')
  }
})

test('a press that gets no answer, or half of one, says so', async () => {
  const { store, call } = await world({ plans: null })
  let down = false
  const halved = { ok: true, status: 200, json: async () => { throw new SyntaxError('half an answer') } }
  const half = async (path, options) => !down ? call(path, options) : down === 'half' ? halved : Promise.reject(new TypeError('Failed to fetch'))
  const press = async (path, act) => {
    const said = []
    for (const how of [true, 'half']) {
      down = false
      const page = await open(path, half)
      down = how
      await act(page)
      await new Promise(done => setTimeout(done, 20))
      said.push(page.$('account-status').textContent)
      assert.equal(page.at(), null)
    }
    assert.equal(said[0], said[1])
    return said[0]
  }
  const button = label => page => page.$('account-upgrade').kids.find(({ textContent }) => textContent === label).on.click()
  assert.equal(await press('/account', button('Upgrade to Pro')), 'Nothing can be bought right now. Try again in a few minutes.')
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active', interval: 'month', stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1' })
  assert.equal(await press('/account', button('Manage billing')), 'Billing is out of reach right now. Try again in a few minutes.')
  for (const path of ['/cloud/device', '/account/device']) {
    assert.equal(await press(path, page => page.press('a1b2c3d4')), 'The accounts are out of reach right now. Try again in a minute.')
  }
})

test('a page that could not sign out a lost computer says so', async () => {
  const { store, call } = await world()
  await store.saveInstallation({ user_id: 'u1', installation_id: 'lost', token_hash: 'h' })
  const page = await open('/account', call)
  store.signOutAll = async () => { throw new Error('no database') }
  const everywhere = page.$('account-leave').kids[1]
  for (let n = 0; n < 2; n++) { everywhere.on.click(); await new Promise(done => setTimeout(done, 20)) }
  assert.match(page.$('account-status').textContent, /still signed in/)
  assert.equal(page.at(), null)
})

/** Somebody with a plan of the real price list, and what the page says about it. */
async function customer(plan, status, until, used = {}) {
  const { store, call } = await world({ plans: null })
  await store.saveEntitlement({ user_id: 'u1', plan, status, until_at: until, interval: 'month', stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1' })
  const period = new Date().toISOString().slice(0, 7)
  await store.recordUsage(Object.entries(used).map(([meter, units]) => ({ user_id: 'u1', meter, period, sequence: 1, units })))
  const page = await open('/account', call)
  const text = id => page.$(id).kids.map(({ textContent }) => textContent)
  const rows = text('account-usage')
  return {
    store, page,
    notices: page.$('account-notices').hidden ? [] : text('account-notices'),
    month: page.$('account-month').hidden ? null : Object.fromEntries(rows.flatMap((name, at) => at % 2 ? [] : [[name, rows[at + 1]]])),
  }
}
const now = () => Math.floor(Date.now() / 1000), week = 7 * 86400

test('a customer sees what the month costs so far, and how near the limit is', async () => {
  const { month } = await customer('pro', 'active', now() + week, { hosted_factory_hour: 12, agent_run: 230, compute_minute: 4000 })
  const { 'At this pace': pace, ...rest } = month
  assert.deepEqual(rest, {
    'Hosted factory': '12 of 730 hours', 'Agent runs': '230 of 200 runs, $3.60 on top of the plan', Compute: '4,000 of 4,000 minutes',
    'So far': '$32.60', Limit: '$100.00 on top of the plan, $96.40 left',
  })
  assert.match(pace, /^\$\d+\.\d\d for the whole month$/)
  const { month: full } = await customer('pro', 'active', now() + week, { compute_minute: 14000 })
  assert.match(full.Limit, /used up, so nothing hosted starts/)
  // Whoever pays for nothing has no month to look at.
  assert.equal((await customer('local', 'active', 0)).month, null)
})

test('a customer decides on the account page what a month may cost at most', async () => {
  const { store, page } = await customer('pro', 'active', now() + week, { agent_run: 250, hosted_factory_hour: 1 })
  const field = page.$('account-cap'), limit = () => page.$('account-usage').kids.at(-1).textContent
  const set = async value => {
    field.value = value
    page.$('account-limit').onsubmit({ preventDefault() {} })
    await new Promise(done => setTimeout(done, 20))
    return page.$('account-status').textContent
  }
  assert.deepEqual([page.$('account-limit').hidden, field.value], [false, '100'])
  assert.equal(await set('$20'), 'From $20 on top of your plan on, nothing hosted starts any more in a month.')
  assert.deepEqual([await store.ownCap('u1'), limit(), field.value], [2000, '$20.00 on top of the plan, $14.00 left', '20'])
  for (const value of ['20.5', '-1', 'ten', '100001']) assert.match(await set(value), /whole dollars, 100,000 at most/)
  assert.equal(await store.ownCap('u1'), 2000)
  assert.equal(await set('0'), 'Nothing hosted starts any more once your plan is used up.')
  assert.equal(limit(), 'nothing on top of the plan, which is used up, so nothing hosted starts any more this month')
  assert.equal(await set(' '), 'Your plan has its usual limit again.')
  assert.deepEqual([await store.ownCap('u1'), field.value], [null, '100'])
  // A contract sets it for an Enterprise.
  assert.equal((await customer('enterprise', 'active', now() + week, { hosted_factory_hour: 1 })).page.$('account-limit').hidden, true)
  // It stops only what is hosted, so nobody sets one before a hosted factory was at work.
  const { page: own, month } = await customer('pro', 'active', now() + week, { agent_run: 250 })
  assert.deepEqual([own.$('account-limit').hidden, month['Agent runs']], [true, '250 of 200 runs, $6.00 on top of the plan'])
})

test('a customer hears that a payment failed before the factory stops', async () => {
  const { notices } = await customer('pro', 'past_due', now() - 3600)
  assert.equal(notices.length, 1)
  assert.match(notices[0], /^Your last payment failed\. Your hosted factory stops on \w+ \d+.*, unless you pay\. Press Manage billing\.$/)
  assert.match((await customer('pro', 'past_due', now() - week)).notices[0], /has stopped/)
  assert.match((await customer('pro', 'canceled', now() - week)).notices[0], /subscription has ended/)
  // Whoever has a plan is not told to choose one.
  for (const [status, said] of [
    ['unpaid', 'Your last payment failed, so your hosted factory has stopped. Press Manage billing to pay.'],
    ['paused', 'Your subscription is paused, so your hosted factory has stopped. Press Manage billing to add a way to pay.'],
  ]) assert.deepEqual((await customer('pro', status, now() + week)).notices, [said])
  // With nothing to say about paying, the page names the next step. Nobody can create a hosted factory yet.
  assert.deepEqual((await customer('pro', 'active', now() + week)).notices, ['Link the factory on your computer. Run spool cloud login there, then spool cloud link in its folder.'])
})
