import test from 'node:test'
import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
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

test('an unchanged pricing file is parsed once; a replaced, missing or repriced one is honored', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'spool-pricing-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const path = join(dir, 'pricing.json')
  const parses = parseSpy(t)
  let stamp = 0
  const write = text => {
    writeFileSync(path, text)
    const at = new Date(Date.parse('2026-01-01T00:00:00Z') + ++stamp * 60_000)
    utimesSync(path, at, at)
  }
  const env = {
    SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
    SPOOL_CLOUD_CHECKOUT: 'open', STRIPE_SECRET_KEY: 'sk_test_aaaaaaaa', SPOOL_TEST_STORE: 'memory',
    STRIPE_PRICE_PRO_MONTHLY: 'price_pro_month', STRIPE_PRICE_CLOUD_MONTHLY: 'price_cloud_one',
    SPOOL_PRICING_FILE: path,
  }
  const text = config(true)
  write(text)
  const { buy, calls } = await member(env)
  const price = () => calls.at(-1)[1]['line_items[0][price]']

  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal(parses(text), 1)
  assert.equal(price(), 'price_cloud_one')

  const closed = config(false)
  write(closed)
  assert.equal((await buy({ plan: 'cloud' })).status, 400)
  assert.equal(parses(closed), 1)

  rmSync(path)
  assert.equal((await buy({ plan: 'cloud' })).status, 503)
  assert.equal((await buy({ plan: 'pro' })).status, 200)
  assert.equal(price(), 'price_pro_month')

  write(text)
  env.STRIPE_PRICE_CLOUD_MONTHLY = 'price_cloud_two'
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
  assert.equal(price(), 'price_cloud_two')
})

test('the cache keeps sixteen files, drops the least recently used and never wraps a custom reader', t => {
  const dir = mkdtempSync(join(tmpdir(), 'spool-pricing-lru-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const parses = parseSpy(t)
  const paths = []
  for (let n = 0; n < 17; n++) {
    const file = join(dir, `p${n}.json`)
    writeFileSync(file, config(true).replaceAll('cloud', `p${n}`))
    const at = new Date(Date.parse('2026-01-01T00:00:00Z') + n * 60_000)
    utimesSync(file, at, at)
    paths.push(file)
  }
  const load = n => loadPricing({ env: { SPOOL_PRICING_FILE: paths[n] } })
  for (let n = 0; n < 17; n++) load(n) // p0 is evicted when p16 lands
  load(2)
  assert.equal(parses(readFileSync(paths[2], 'utf8')), 1) // p2 stayed cached
  load(0)
  assert.equal(parses(readFileSync(paths[0], 'utf8')), 2) // p0 had been dropped
  load(1)
  assert.equal(parses(readFileSync(paths[1], 'utf8')), 2) // p1 was the next one out
  let reads = 0
  const read = () => { reads++; return config(true) }
  loadPricing({ env: { SPOOL_PRICING_FILE: join(dir, 'other.json') }, read })
  loadPricing({ env: { SPOOL_PRICING_FILE: join(dir, 'other.json') }, read })
  assert.equal(reads, 2)
})
