import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../lib/store.mjs'
import { open as openSeal } from '../../lib/cloud.mjs'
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
    { id: 'pro', name: 'Pro', price: { amount: 29, currency: 'usd', interval: 'month' }, stripePriceId: 'price_pro_month', priceEnv: { year: 'STRIPE_PRICE_PRO_ANNUAL' }, quotas: { factories: 5 } },
    { id: 'team', name: 'Team', price: { amount: 39, currency: 'usd', interval: 'month' }, stripePriceId: 'price_team_month', priceEnv: {}, quotas: { factories: 20 } },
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
async function member({ app = world(), calls = [], customer = 'cus_1', githubUser = { id: 42, login: 'octocat', name: 'Octocat' } } = {}) {
  const jar = await signIn(app, githubUser)
  app.store.hitLimit = async () => 1 // That limit has a test of its own.
  app.options.fetcher = async (url, init) => {
    calls.push([init?.headers ?? {}, Object.fromEntries(new URLSearchParams(String(init?.body)))])
    return Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
  }
  const user = await app.store.userByGithub(String(githubUser.id))
  if (customer) await app.store.keepCustomer(user.user_id, customer)
  const headers = { cookie: cookieHeader(jar), 'content-type': 'application/json' }
  const { csrf } = await (await app.account(req('/api/account', { headers }))).json()
  return {
    app, calls, user,
    buy: body => app.checkout(req('/api/billing/checkout', { method: 'POST', headers: { ...headers, 'x-csrf-token': csrf }, body })),
  }
}

async function linkFactories(store, userId, prefix, count) {
  for (const n of Array.from({ length: count }, (_, i) => i + 1)) {
    await store.addFactory({ user_id: userId, factory_id: prefix + n })
  }
}

test('a plan smaller than the linked factories is refused before Stripe, and the one that fits sells', async () => {
  const { app, buy, calls, user } = await member()
  await linkFactories(app.store, user.user_id, 'f', 6)
  const refused = await buy({ plan: 'pro', interval: 'month' })
  assert.equal(refused.status, 409)
  assert.deepEqual(await refused.json(), { error: 'plan_factory_limit', limit: 5, linked: 6, suggestion: 'team' })
  assert.equal(calls.length, 0)
  const started = await buy({ plan: 'team', interval: 'month' })
  assert.equal(started.status, 200)
  assert.match((await started.json()).url, /^https:\/\/checkout\.stripe\.com\//)
  assert.equal(calls.length, 1)
})

test('a plan that fits the linked factories sells, however many somebody else has', async () => {
  const app = world()
  const calls = []
  const first = await member({ app, calls })
  const second = await member({ app, calls, githubUser: { id: 43, login: 'hubot', name: 'Hubot' } })
  await linkFactories(app.store, first.user.user_id, 'f', 5)
  await linkFactories(app.store, second.user.user_id, 'g', 8)
  const started = await first.buy({ plan: 'pro', interval: 'month' })
  assert.equal(started.status, 200)
  assert.match((await started.json()).url, /^https:\/\/checkout\.stripe\.com\//)
  assert.equal(calls.length, 1)
})
