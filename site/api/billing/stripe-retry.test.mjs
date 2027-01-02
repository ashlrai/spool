import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../lib/store.mjs'
import { open as openSeal, sha256 } from '../../lib/cloud.mjs'
import { handler as github } from '../auth/github.mjs'
import { handler as callback } from '../auth/callback.mjs'
import { handler as account } from '../account.mjs'
import { handler as checkout } from './checkout.mjs'

const origin = 'https://spoolsf.com'
const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = {
  SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
  SPOOL_CLOUD_CHECKOUT: 'open', STRIPE_SECRET_KEY: 'sk_test_aaaaaaaa', STRIPE_PRICE_PRO_ANNUAL: 'price_pro_year',
  SPOOL_TEST_STORE: 'memory',
}
const pricing = {
  defaultPlan: 'free',
  plans: [
    { id: 'free', name: 'Free', quotas: { factories: 1 } },
    { id: 'pro', name: 'Pro', price: { amount: 29, currency: 'usd', interval: 'month' }, stripePriceId: 'price_pro_month', priceEnv: { year: 'STRIPE_PRICE_PRO_ANNUAL' }, quotas: { factories: 3 } },
  ],
}
const session = () => Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
const down = (status, headers) => Response.json({ error: { message: 'stripe unavailable' } }, { status, headers })

function cookies(response) {
  return Object.fromEntries((response.headers.getSetCookie?.() ?? []).map(row => {
    const [pair] = row.split(';')
    const i = pair.indexOf('=')
    return [pair.slice(0, i), pair.slice(i + 1)]
  }))
}
function cookieHeader(jar) {
  return Object.entries(jar).filter(([, value]) => value).map(([key, value]) => `${key}=${value}`).join('; ')
}
function req(path, { method = 'GET', headers = {}, body } = {}) {
  return new Request(origin + path, {
    method, headers: { origin, 'x-vercel-forwarded-for': '203.0.113.8', ...headers },
    ...(body === undefined ? {} : { body: typeof body === 'string' ? body : JSON.stringify(body) }),
  })
}

function world() {
  const store = memoryStore()
  const options = { env, store, pricing, now: () => Date.parse('2026-12-30T12:00:00Z') }
  return {
    store, options,
    github: github(options), callback: callback(options),
    account: account(options), checkout: checkout(options),
  }
}

async function signIn(app, jar = {}) {
  const start = await app.github(req('/api/auth/github'))
  assert.equal(start.status, 303)
  Object.assign(jar, cookies(start))
  const sealed = openSeal(secret, jar.spool_oauth)
  app.options.fetcher = async url => {
    if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
    if (String(url).includes('api.github.com/user')) return Response.json({ id: 42, login: 'octocat', name: 'Octocat' })
    throw new Error(url)
  }
  const done = await app.callback(new Request(origin + '/api/auth/callback?code=ok&state=' + sealed.state, {
    headers: { cookie: cookieHeader(jar), 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
  assert.equal(done.status, 303)
  Object.assign(jar, cookies(done))
  return jar
}

/** Somebody who is signed in. Stripe calls land in calls as [headers, form fields]. */
async function member({ respond } = {}) {
  const app = world()
  const calls = []
  const jar = await signIn(app)
  app.store.hitLimit = async () => 1 // That limit has a test of its own.
  app.options.fetcher = async (url, init) => {
    calls.push([init?.headers ?? {}, Object.fromEntries(new URLSearchParams(String(init?.body)))])
    return respond(url, init)
  }
  const user = await app.store.userByGithub('42')
  await app.store.keepCustomer(user.user_id, 'cus_1')
  const headers = { cookie: cookieHeader(jar), 'content-type': 'application/json' }
  const { csrf } = await (await app.account(req('/api/account', { headers }))).json()
  return {
    app, calls, user,
    buy: body => app.checkout(req('/api/billing/checkout', { method: 'POST', headers: { ...headers, 'x-csrf-token': csrf }, body })),
  }
}

test('a checkout with a client_request_id sends the same form again after a 503', async () => {
  const answers = [() => down(503), session]
  const { buy, calls, user } = await member({ respond: () => answers.shift()() })
  const started = await buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })
  assert.equal(started.status, 200)
  assert.deepEqual(await started.json(), { url: 'https://checkout.stripe.com/c/pay/cs_test' })
  assert.equal(calls.length, 2)
  assert.deepEqual(calls[1], calls[0])
  const key = 'checkout-' + sha256(JSON.stringify([user.user_id, 'req_1', 'cus_1']))
  assert.equal(calls[0][0]['Idempotency-Key'], key)
  assert.equal(calls[0][1]['line_items[0][price]'], 'price_pro_year')
})

test('a short Retry-After replaces the wait before the second try', async () => {
  const answers = [() => down(503, { 'Retry-After': '0' }), session]
  const { buy, calls } = await member({ respond: () => answers.shift()() })
  const started = await buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })
  assert.equal(started.status, 200)
  assert.equal(calls.length, 2)
})

test('a Retry-After past one second is not waited on', async () => {
  const { buy, calls } = await member({ respond: () => down(503, { 'Retry-After': '2' }) })
  const failed = await buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })
  assert.equal(failed.status, 503)
  assert.equal(calls.length, 1)
})

test('without a client_request_id a 503 is not sent again, and neither is a 400', async () => {
  const anon = await member({ respond: () => down(503) })
  assert.equal((await anon.buy({ plan: 'pro', interval: 'year' })).status, 503)
  assert.equal(anon.calls.length, 1)
  const client = await member({ respond: () => down(400) })
  assert.equal((await client.buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })).status, 503)
  assert.equal(client.calls.length, 1)
})

test('a second passing failure is not sent a third time', async () => {
  const { buy, calls } = await member({ respond: () => down(503) })
  assert.equal((await buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })).status, 503)
  assert.equal(calls.length, 2)
})

test('a Stripe request that never settles fails the checkout after six seconds', async t => {
  const { buy, calls } = await member({ respond: () => new Promise(() => {}) })
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const pending = buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })
  while (!calls.length) await new Promise(done => setImmediate(done))
  t.mock.timers.tick(6000)
  const failed = await pending
  assert.equal(failed.status, 503)
  assert.equal(calls.length, 1)
})
