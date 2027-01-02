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

async function signIn(app, githubUser, jar = {}) {
  const start = await app.github(req('/api/auth/github'))
  assert.equal(start.status, 303)
  Object.assign(jar, cookies(start))
  const sealed = openSeal(secret, jar.spool_oauth)
  app.options.fetcher = async url => {
    if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
    if (String(url).includes('api.github.com/user')) return Response.json(githubUser)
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
async function member({ app = world(), calls = [], customer = 'cus_1', githubUser = { id: 42, login: 'octocat', name: 'Octocat' }, respond } = {}) {
  const jar = await signIn(app, githubUser)
  app.store.hitLimit = async () => 1 // That limit has a test of its own.
  app.options.fetcher = async (url, init) => {
    calls.push([init?.headers ?? {}, Object.fromEntries(new URLSearchParams(String(init?.body)))])
    return respond ? respond(url, init) : Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
  }
  const user = await app.store.userByGithub(String(githubUser.id))
  if (customer) await app.store.keepCustomer(user.user_id, customer)
  const headers = { cookie: cookieHeader(jar), 'content-type': 'application/json' }
  const { csrf } = await (await app.account(req('/api/account', { headers }))).json()
  return {
    app, calls, user, me: async () => (await app.account(req('/api/account', { headers }))).json(),
    buy: body => app.checkout(req('/api/billing/checkout', { method: 'POST', headers: { ...headers, 'x-csrf-token': csrf }, body })),
  }
}

test('a retried checkout reuses one Stripe Checkout session and keeps the interval', async () => {
  const { buy, calls, user } = await member()
  for (const attempt of [1, 2]) {
    const started = await buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })
    assert.equal(started.status, 200, `attempt ${attempt}`)
  }
  assert.equal(calls.length, 2)
  const key = 'checkout-' + sha256(JSON.stringify([user.user_id, 'req_1', 'cus_1']))
  for (const [headers, form] of calls) {
    assert.equal(headers['Idempotency-Key'], key)
    assert.equal(form['metadata[interval]'], 'year')
    assert.equal(form['subscription_data[metadata][interval]'], 'year')
    assert.equal(form['line_items[0][price]'], 'price_pro_year')
  }
})

test('the same request id from another customer gets a different key', async () => {
  const app = world()
  const calls = []
  const first = await member({ app, calls })
  assert.equal((await first.buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })).status, 200)
  const second = await member({ app, calls, githubUser: { id: 43, login: 'hubot', name: 'Hubot' } })
  assert.equal((await second.buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })).status, 200)
  assert.equal(calls.length, 2)
  assert.notEqual(calls[0][0]['Idempotency-Key'], calls[1][0]['Idempotency-Key'])
  assert.match(calls[1][0]['Idempotency-Key'], /^checkout-[0-9a-f]{64}$/)
})

test('a key Stripe knows under different parameters answers 409', async () => {
  const { buy } = await member({
    respond: () => Response.json({
      error: { type: 'idempotency_error', message: 'Keys for idempotent requests can only be used with the same parameters they were first used with.' },
    }, { status: 400 }),
  })
  const conflict = await buy({ plan: 'pro', interval: 'year', client_request_id: 'req_1' })
  assert.equal(conflict.status, 409)
  assert.deepEqual(await conflict.json(), { error: 'checkout_request_conflict' })
})

test('a request without a client_request_id sends no Idempotency-Key', async () => {
  const { buy, calls } = await member()
  const started = await buy({ plan: 'pro', interval: 'year' })
  assert.equal(started.status, 200)
  assert.equal(calls.length, 1)
  assert.equal(calls[0][0]['Idempotency-Key'], undefined)
  assert.equal(calls[0][1]['metadata[interval]'], 'year')
})

test('a client_request_id outside the allowed shape is refused before Stripe', async () => {
  const { buy, calls } = await member()
  for (const bad of ['', 'has space', 'bad!', 'x'.repeat(129), 42, null]) {
    const refused = await buy({ plan: 'pro', interval: 'year', client_request_id: bad })
    assert.equal(refused.status, 400, JSON.stringify(bad))
  }
  assert.equal(calls.length, 0)
})

test('an account gets one customer at Stripe before its first checkout, and buys everything with it', async () => {
  const made = new Map(), kept = []
  const { app, buy, calls, user, me } = await member({ customer: null, respond: async (url, init) => {
    if (!url.endsWith('/v1/customers')) {
      kept.push((await app.store.entitlement(user.user_id)).stripe_customer_id)
      return Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
    }
    // Stripe answers the same key with the same customer.
    const key = init.headers['Idempotency-Key']
    if (!made.has(key)) made.set(key, 'cus_' + (made.size + 1))
    return Response.json({ id: made.get(key) })
  } })
  const before = await me()
  // Two presses at once, and one more later.
  const both = await Promise.all([buy({ plan: 'pro' }), buy({ plan: 'pro', interval: 'year' })])
  assert.deepEqual(both.map(({ status }) => status), [200, 200])
  assert.equal((await buy({ plan: 'pro' })).status, 200)
  assert.deepEqual([...made.values()], ['cus_1'])
  assert.deepEqual(kept, ['cus_1', 'cus_1', 'cus_1'])
  const sessions = calls.filter(([, form]) => form.mode)
  assert.deepEqual(sessions.map(([, form]) => form.customer), ['cus_1', 'cus_1', 'cus_1'])
  // The name and the address that somebody types there are for the invoices.
  assert.deepEqual([sessions[0][1]['customer_update[name]'], sessions[0][1]['customer_update[address]']], ['auto', 'auto'])
  assert.deepEqual(calls.filter(([, form]) => !form.mode).map(([, form]) => form), Array(2).fill({ 'metadata[user_id]': user.user_id }))
  // Who has bought nothing yet has the same plan as before.
  assert.deepEqual((await me()).plan, before.plan)
  assert.deepEqual((await me()).quotas, before.quotas)
})

test('without a customer at Stripe nothing is sold', async () => {
  const { app, buy, calls, user } = await member({ customer: null, respond: url => Response.json(url.endsWith('/v1/customers') ? {} : { url: 'https://checkout.stripe.com/c/pay/cs_test' }) })
  assert.equal((await buy({ plan: 'pro' })).status, 503)
  assert.equal(calls.length, 1)
  assert.equal(await app.store.entitlement(user.user_id), null)
})

test('whoever has a customer that Stripe does not know any more gets a new one and can buy', async () => {
  // Stripe answers the same key with the same answer, also after what it made is gone.
  const answers = new Map(), gone = new Set(['cus_test'])
  let made = 0
  const { app, buy, calls, user } = await member({ customer: 'cus_test', respond: async (url, init) => {
    const key = init.headers['Idempotency-Key'], customer = init.body.get('customer')
    if (url.endsWith('/v1/customers')) {
      if (!answers.has(key)) answers.set(key, { id: 'cus_' + ++made })
      return Response.json(answers.get(key))
    }
    return gone.has(customer)
      ? Response.json({ error: { type: 'invalid_request_error', code: 'resource_missing', param: 'customer', message: `No such customer: '${customer}'` } }, { status: 400 })
      : Response.json({ url: 'https://checkout.stripe.com/c/' + customer })
  } })
  const kept = async () => (await app.store.entitlement(user.user_id)).stripe_customer_id
  const url = async body => (await (await buy(body)).json()).url
  assert.equal(await url({ plan: 'pro', client_request_id: 'req_1' }), 'https://checkout.stripe.com/c/cus_1')
  assert.equal(await kept(), 'cus_1')
  // Neither try was sent with the key of the other, for Stripe takes a key only with what it first came with.
  const sessions = calls.filter(([, form]) => form.mode)
  assert.equal(new Set(sessions.map(([headers]) => headers['Idempotency-Key'])).size, 2)
  gone.add('cus_1')
  assert.equal(await url({ plan: 'pro' }), 'https://checkout.stripe.com/c/cus_2')
  assert.equal(await kept(), 'cus_2')
  // One more try and no third one.
  gone.add('cus_2').add('cus_3')
  const before = calls.length
  assert.equal((await buy({ plan: 'pro' })).status, 503)
  assert.equal(calls.length, before + 3)
})

test('a price that Stripe does not know makes no new customer', async () => {
  const { app, buy, calls, user } = await member({
    respond: () => Response.json({ error: { type: 'invalid_request_error', code: 'resource_missing', param: 'line_items[0][price]' } }, { status: 400 }),
  })
  assert.equal((await buy({ plan: 'pro' })).status, 503)
  assert.equal(calls.length, 1)
  assert.equal((await app.store.entitlement(user.user_id)).stripe_customer_id, 'cus_1')
})
