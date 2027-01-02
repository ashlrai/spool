import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from './store.mjs'
import { hmac, open as openSeal, sessionCookie } from './cloud.mjs'
import { loadPricing } from './pricing.mjs'
import { handler as github } from '../api/auth/github.mjs'
import { handler as callback } from '../api/auth/callback.mjs'
import { handler as checkout } from '../api/billing/checkout.mjs'

const origin = 'https://spoolsf.com'
const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'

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

function world(env) {
  const store = memoryStore()
  const options = { env, store, now: () => Date.parse('2026-12-30T12:00:00Z') }
  return {
    store, options,
    github: github(options), callback: callback(options), checkout: checkout(options),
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
async function member(env) {
  const calls = []
  const app = world(env)
  const jar = await signIn(app)
  await app.store.keepCustomer((await app.store.userByGithub('42')).user_id, 'cus_1')
  app.store.hitLimit = async () => 1 // That limit has a test of its own.
  app.options.fetcher = async (url, init) => {
    calls.push([init?.headers ?? {}, Object.fromEntries(new URLSearchParams(String(init?.body)))])
    return Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
  }
  const headers = { cookie: cookieHeader(jar), 'content-type': 'application/json' }
  const csrf = hmac(secret, 'csrf:' + jar[sessionCookie])
  return {
    app, calls,
    buy: body => app.checkout(req('/api/billing/checkout', { method: 'POST', headers: { ...headers, 'x-csrf-token': csrf }, body })),
  }
}

/** Counts JSON.parse calls with exactly this text; restored when the test ends. */
function parseSpy(t) {
  const seen = []
  const realParse = JSON.parse
  JSON.parse = (text, reviver) => { seen.push(text); return realParse(text, reviver) }
  t.after(() => { JSON.parse = realParse })
  return text => seen.filter(value => value === text).length
}

const config = open => JSON.stringify({
  currency: 'usd', defaultPlan: 'free',
  plans: [
    { id: 'free', name: 'Free', monthly_usd: 0, included: { linked_repos: 1 } },
    { id: 'cloud', name: 'Cloud', monthly_usd: 20, checkout: open, stripe_price_monthly_env: 'STRIPE_PRICE_CLOUD_MONTHLY', included: { linked_repos: 3 } },
  ],
})

function env(extra = {}) {
  return {
    SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
    SPOOL_CLOUD_CHECKOUT: 'open', STRIPE_SECRET_KEY: 'sk_test_aaaaaaaa', SPOOL_TEST_STORE: 'memory',
    STRIPE_PRICE_CLOUD_MONTHLY: 'price_cloud_one',
    ...extra,
  }
}

test('an unchanged SPOOL_PRICING text is parsed once, a repriced env wins, an invalid one stays unavailable', async t => {
  const parses = parseSpy(t)
  const text = config(true)
  const world1 = env({ SPOOL_PRICING: text })
  const { buy, calls } = await member(world1)
  const price = () => calls.at(-1)[1]['line_items[0][price]']

  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal(parses(text), 1)
  assert.equal(price(), 'price_cloud_one')

  world1.STRIPE_PRICE_CLOUD_MONTHLY = 'price_cloud_two'
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal(price(), 'price_cloud_two')
  assert.equal(parses(text), 1)

  const bad = '{cloud: not json'
  world1.SPOOL_PRICING = bad
  assert.equal((await buy({ plan: 'cloud' })).status, 503)
  assert.equal((await buy({ plan: 'cloud' })).status, 503)
  assert.equal(parses(bad), 1)
})

test('an unchanged STRIPE_PRICE_IDS text is parsed once and its new value wins when it changes', async t => {
  const parses = parseSpy(t)
  const ids = JSON.stringify({ cloud: 'price_from_ids' })
  const world2 = env({ SPOOL_PRICING: config(true), STRIPE_PRICE_IDS: ids })
  const { buy, calls } = await member(world2)
  const price = () => calls.at(-1)[1]['line_items[0][price]']

  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal(parses(ids), 1)
  assert.equal(price(), 'price_from_ids')

  world2.STRIPE_PRICE_IDS = JSON.stringify({ cloud: 'price_ids_two' })
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal(price(), 'price_ids_two')
})

test('each load returns a fresh plan list and plan objects for identical env text', () => {
  const options = { env: env({ SPOOL_PRICING: config(true) }) }
  const one = loadPricing(options)
  const two = loadPricing(options)
  assert.notEqual(one, two)
  assert.notEqual(one.plans, two.plans)
  assert.notEqual(one.plans[1], two.plans[1])
  assert.deepEqual(one, two)
})
