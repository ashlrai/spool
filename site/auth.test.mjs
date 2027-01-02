import test from 'node:test'
import assert from 'node:assert/strict'
import { createHmac } from 'node:crypto'
import { memoryStore } from './lib/store.mjs'
import { handler as github } from './api/auth/github.mjs'
import { handler as callback } from './api/auth/callback.mjs'
import { handler as signout } from './api/auth/signout.mjs'
import { handler as deviceStart } from './api/auth/device/start.mjs'
import { handler as devicePoll } from './api/auth/device/poll.mjs'
import { handler as deviceApprove } from './api/auth/device/approve.mjs'
import { handler as account } from './api/account.mjs'
import { handler as entitlements } from './api/account/entitlements.mjs'
import { handler as quota } from './api/account/quota.mjs'
import { handler as checkout } from './api/billing/checkout.mjs'
import { handler as webhook } from './api/billing/webhook.mjs'
import { handler as session } from './api/auth/session.mjs'
import { open as openSeal } from './lib/cloud.mjs'
import { loadPricing } from './lib/pricing.mjs'
import { readFileSync } from 'node:fs'

const origin = 'https://spoolsf.com'
const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const pricing = {
  defaultPlan: 'free',
  plans: [
    { id: 'free', name: 'Free', quotas: { factories: 1 } },
    { id: 'cloud', name: 'Cloud', price: { amount: 20, currency: 'usd', interval: 'month' }, stripePriceId: 'price_test_cloud', quotas: { factories: 3 } },
  ],
}
const env = {
  SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
  SPOOL_CLOUD_CHECKOUT: 'open', STRIPE_SECRET_KEY: 'sk_test_aaaaaaaa', STRIPE_WEBHOOK_SECRET: 'whsec_test_aaaaaaaa',
  SPOOL_TEST_STORE: 'memory',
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

function world(fetcher) {
  const store = memoryStore()
  const options = { env, store, pricing, fetcher, now: () => Date.parse('2026-12-30T12:00:00Z') }
  return {
    store, options,
    github: github(options), callback: callback(options), signout: signout(options),
    deviceStart: deviceStart(options), devicePoll: devicePoll(options), deviceApprove: deviceApprove(options),
    account: account(options), entitlements: entitlements(options), quota: quota(options),
    checkout: checkout(options), webhook: webhook(options),
  }
}

async function signIn(app, jar = {}) {
  const start = await app.github(req('/api/auth/github'))
  assert.equal(start.status, 303)
  Object.assign(jar, cookies(start))
  const sealed = openSeal(secret, jar.spool_oauth)
  const fetchGithub = async (url, options) => {
    if (String(url).includes('/login/oauth/access_token')) {
      const body = JSON.parse(options.body)
      assert.equal(body.code_verifier, sealed.verifier)
      return Response.json({ access_token: 'gho_test' })
    }
    if (String(url).includes('api.github.com/user')) return Response.json({ id: 42, login: 'octocat', name: 'Octocat' })
    throw new Error(url)
  }
  app.options.fetcher = fetchGithub
  const done = await app.callback(new Request(origin + '/api/auth/callback?code=ok&state=' + sealed.state, {
    headers: { cookie: cookieHeader(jar), 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
  assert.equal(done.status, 303)
  Object.assign(jar, cookies(done))
  return jar
}

test('GitHub sign-in sets a host-only session cookie and rejects a mismatched state', async () => {
  const app = world()
  const start = await app.github(req('/api/auth/github'))
  const set = start.headers.getSetCookie()[0]
  assert.match(set, /HttpOnly/)
  assert.match(set, /Secure/)
  assert.match(set, /SameSite=Lax/)
  assert.match(set, /Path=\//)
  assert.doesNotMatch(set, /Domain=/i)
  const jar = cookies(start)
  const bad = await app.callback(new Request(origin + '/api/auth/callback?code=ok&state=nope', {
    headers: { cookie: cookieHeader(jar), 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
  assert.equal(bad.status, 303)
  assert.match(bad.headers.get('location'), /error=csrf/)
  const session = await signIn(world())
  assert.ok(session.spool_session)
  const flags = (await world().github(req('/api/auth/github'))).headers.getSetCookie()[0]
  assert.match(flags, /Secure/)
})

test('two pages that sign in at the same time both come back to where they began', async () => {
  const app = world(async url => String(url).includes('/login/oauth/access_token')
    ? Response.json({ access_token: 'gho_test' }) : Response.json({ id: 42, login: 'octocat', name: 'Octocat' }))
  const jar = {}
  const begin = async next => {
    const start = await app.github(req('/api/auth/github?next=' + next, { headers: { cookie: cookieHeader(jar) } }))
    Object.assign(jar, cookies(start))
    return new URL(start.headers.get('location')).searchParams.get('state')
  }
  const back = async state => {
    const done = await app.callback(req('/api/auth/callback?code=ok&state=' + state, { headers: { cookie: cookieHeader(jar) } }))
    Object.assign(jar, cookies(done))
    return done.headers.get('location')
  }
  const states = [await begin('/account'), await begin('/cloud/device'), await begin('/account/device')]
  // One that nobody here began ends none of them.
  assert.equal(await back('nope'), origin + '/account?error=csrf')
  assert.equal(await back(states[1]), origin + '/cloud/device')
  assert.equal(await back(states[0]), origin + '/account')
  // Each counts once.
  assert.equal(await back(states[0]), origin + '/account?error=csrf')
  assert.equal(await back(states[2]), origin + '/account/device')
  assert.equal(jar.spool_oauth, '')
})

test('account, CSRF sign-out, device login, quota and entitlements', async () => {
  const app = world()
  const jar = await signIn(app)
  const headers = { cookie: cookieHeader(jar) }
  const me = await app.account(req('/api/account', { headers }))
  assert.equal(me.status, 200)
  const body = await me.json()
  assert.equal(body.user.login, 'octocat')
  assert.equal(body.plan.id, 'free')
  assert.equal(body.csrf.length > 10, true)
  const denied = await app.signout(req('/api/auth/signout', {
    method: 'POST', headers: { ...headers, 'content-type': 'application/json' }, body: { csrf: 'wrong' },
  }))
  assert.equal(denied.status, 403)
  const started = await app.deviceStart(req('/api/auth/device/start', { method: 'POST' }))
  assert.equal(started.status, 200)
  const device = await started.json()
  const pending = await app.devicePoll(req('/api/auth/device/poll', {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: { device_code: device.device_code },
  }))
  assert.equal((await pending.json()).error, 'authorization_pending')
  const approved = await app.deviceApprove(req('/api/auth/device/approve', {
    method: 'POST', headers: { ...headers, 'content-type': 'application/json', 'x-csrf-token': body.csrf },
    body: { user_code: device.user_code, csrf: body.csrf },
  }))
  assert.equal(approved.status, 200)
  const polled = await app.devicePoll(req('/api/auth/device/poll', {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: { device_code: device.device_code },
  }))
  const token = await polled.json()
  assert.equal(token.token_type, 'Bearer')
  const cli = await app.account(req('/api/account', { headers: { authorization: 'Bearer ' + token.token } }))
  assert.equal(cli.status, 200)
  const allowed = await app.quota(req('/api/account/quota?name=factories', { headers }))
  assert.equal(allowed.status, 200)
  await app.store.addFactory({ factory_id: 'f1', user_id: (await app.store.userByGithub('42')).user_id, pool_sha256: '0'.repeat(64) })
  const blocked = await app.quota(req('/api/account/quota?name=factories', { headers }))
  assert.equal(blocked.status, 403)
  const plan = await app.entitlements(req('/api/account/entitlements', { headers }))
  assert.equal((await plan.json()).planId, 'free')
  const out = await app.signout(req('/api/auth/signout', {
    method: 'POST', headers: { ...headers, 'content-type': 'application/json', 'x-csrf-token': body.csrf },
    body: { csrf: body.csrf },
  }))
  assert.equal(out.status, 200)
  assert.match(out.headers.getSetCookie()[0], /Max-Age=0/)
})

test('checkout reads the paid plan from pricing config and refuses a missing CSRF token', async () => {
  const calls = []
  const stripe = async (url, options) => {
    calls.push([url, options])
    return Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
  }
  const app = world(stripe)
  const jar = await signIn(app)
  await app.store.keepCustomer((await app.store.userByGithub('42')).user_id, 'cus_1')
  app.options.fetcher = stripe
  const me = await (await app.account(req('/api/account', { headers: { cookie: cookieHeader(jar) } }))).json()
  const noCsrf = await app.checkout(req('/api/billing/checkout', {
    method: 'POST', headers: { cookie: cookieHeader(jar), 'content-type': 'application/json' }, body: { plan: 'cloud' },
  }))
  assert.equal(noCsrf.status, 403)
  const started = await app.checkout(req('/api/billing/checkout', {
    method: 'POST',
    headers: { cookie: cookieHeader(jar), 'content-type': 'application/json', 'x-csrf-token': me.csrf },
    body: { plan: 'cloud', csrf: me.csrf },
  }))
  assert.equal(started.status, 200)
  assert.equal((await started.json()).url, 'https://checkout.stripe.com/c/pay/cs_test')
  assert.match(String(calls[0][1].body), /price_test_cloud/)
  assert.doesNotMatch(JSON.stringify(pricing), /price_live/)
})

/** Somebody who is signed in, with what each of their requests needs. */
async function member(settings = {}) {
  const calls = []
  const app = world()
  const jar = await signIn(app)
  await app.store.keepCustomer((await app.store.userByGithub('42')).user_id, 'cus_1')
  app.store.hitLimit = async () => 1 // That limit has a test of its own.
  Object.assign(app.options, settings, { fetcher: async (url, { body }) => {
    calls.push(Object.fromEntries(new URLSearchParams(String(body))))
    return Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
  } })
  const headers = { cookie: cookieHeader(jar), 'content-type': 'application/json' }
  const { csrf } = await (await app.account(req('/api/account', { headers }))).json()
  const stamp = Math.floor(app.options.now() / 1000)
  return {
    app, calls, me: async () => (await app.account(req('/api/account', { headers }))).json(), user: await app.store.userByGithub('42'),
    buy: body => app.checkout(req('/api/billing/checkout', { method: 'POST', headers: { ...headers, 'x-csrf-token': csrf }, body })),
    stripe: event => {
      const body = JSON.stringify(event)
      const v1 = createHmac('sha256', env.STRIPE_WEBHOOK_SECRET).update(`${stamp}.${body}`).digest('hex')
      return app.webhook(req('/api/billing/webhook', { method: 'POST', headers: { 'stripe-signature': `t=${stamp},v1=${v1}` }, body }))
    },
  }
}
const bought = (user, subscription, id = 'evt_' + subscription) => ({
  id, type: 'checkout.session.completed',
  data: { object: { client_reference_id: user.user_id, customer: 'cus_1', subscription, metadata: { plan_id: 'cloud' } } },
})

test('checkout asks for the price, the interval and the seats that the pricing file names', async () => {
  const prices = { STRIPE_PRICE_PRO_MONTHLY: 'price_pro_month', STRIPE_PRICE_PRO_ANNUAL: 'price_pro_year', STRIPE_PRICE_TEAM_MONTHLY: 'price_team_month' }
  const { buy, calls } = await member({ pricing: undefined, env: { ...env, ...prices } })
  const item = () => { const { 'line_items[0][price]': price, 'line_items[0][quantity]': seats, 'line_items[0][adjustable_quantity][minimum]': least } = calls.at(-1); return [price, seats, least] }
  assert.equal((await buy({ plan: 'pro' })).status, 200)
  assert.deepEqual(item(), ['price_pro_month', '1', undefined])
  assert.equal((await buy({ plan: 'pro', interval: 'year' })).status, 200)
  assert.deepEqual(item(), ['price_pro_year', '1', undefined])
  // Without a number, a team begins with the fewest seats, and can add some on the page of Stripe.
  assert.equal((await buy({ plan: 'team' })).status, 200)
  assert.deepEqual(item(), ['price_team_month', '2', '2'])
  assert.equal((await buy({ plan: 'team', seats: 7 })).status, 200)
  assert.deepEqual(item(), ['price_team_month', '7', '2'])
  const before = calls.length
  for (const [body, status] of [[{ plan: 'team', seats: 1 }, 400], [{ plan: 'team', seats: 2.5 }, 400], [{ plan: 'pro', seats: 2 }, 400],
    [{ plan: 'pro', interval: 'week' }, 400], [{ plan: 'enterprise' }, 400], [{ plan: 'local' }, 400], [{ plan: 'team', interval: 'year' }, 503], [{ plan: 'none' }, 503]]) {
    assert.equal((await buy(body)).status, status, JSON.stringify(body))
  }
  assert.equal(calls.length, before)
})

test('whoever has a subscription cannot buy a second one', async () => {
  const { buy, stripe, user, me, calls } = await member()
  assert.equal((await me()).plan.subscribed, false)
  await stripe(bought(user, 'sub_1'))
  const refused = await buy({ plan: 'cloud' })
  assert.equal(refused.status, 409)
  assert.equal((await refused.json()).manage, true)
  assert.equal(calls.length, 0)
  // Nor while a payment is late. Once it is over they can come back.
  const object = { id: 'sub_1', customer: 'cus_1', status: 'past_due' }
  await stripe({ id: 'evt_late', type: 'customer.subscription.updated', data: { object } })
  assert.equal((await buy({ plan: 'cloud' })).status, 409)
  assert.equal((await me()).plan.subscribed, true)
  await stripe({ id: 'evt_over', type: 'customer.subscription.deleted', data: { object } })
  assert.equal((await me()).plan.subscribed, false)
  assert.equal((await buy({ plan: 'cloud' })).status, 200)
})

test('the end of an earlier subscription takes nothing from the one after it', async () => {
  const { app, stripe, user } = await member()
  await stripe(bought(user, 'sub_1'))
  await stripe(bought(user, 'sub_2'))
  await stripe({ id: 'evt_end', type: 'customer.subscription.deleted', data: { object: { id: 'sub_1', customer: 'cus_1', status: 'canceled' } } })
  const { plan, status, stripe_subscription_id } = await app.store.entitlement(user.user_id)
  assert.deepEqual([plan, status, stripe_subscription_id], ['cloud', 'active', 'sub_2'])
})

test('a payment that could not be saved is saved when Stripe sends it again', async () => {
  const { app, stripe, user } = await member()
  const save = app.store.saveEntitlement
  app.store.saveEntitlement = async () => { throw new Error('store') }
  assert.equal((await stripe(bought(user, 'sub_1'))).status, 503)
  app.store.saveEntitlement = save
  assert.deepEqual(await (await stripe(bought(user, 'sub_1'))).json(), { received: true })
  assert.equal((await app.store.entitlement(user.user_id)).plan, 'cloud')
  assert.equal((await (await stripe(bought(user, 'sub_1'))).json()).duplicate, true)
})

test('webhook signatures, entitlement updates and duplicate events', async () => {
  const app = world()
  await signIn(app)
  const user = await app.store.userByGithub('42')
  const payload = JSON.stringify({
    id: 'evt_1', type: 'checkout.session.completed',
    data: { object: { client_reference_id: user.user_id, customer: 'cus_1', subscription: 'sub_1', metadata: { user_id: user.user_id, plan_id: 'cloud', interval: 'month' } } },
  })
  const stamp = Math.floor(Date.parse('2026-12-30T12:00:00Z') / 1000)
  const sign = body => `t=${stamp},v1=${createHmac('sha256', env.STRIPE_WEBHOOK_SECRET).update(`${stamp}.${body}`).digest('hex')}`
  const bad = await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': 't=1,v1=00', 'content-type': 'application/json' }, body: payload,
  }))
  assert.equal(bad.status, 400)
  const ok = await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': sign(payload), 'content-type': 'application/json' }, body: payload,
  }))
  assert.equal(ok.status, 200)
  assert.equal((await app.store.entitlement(user.user_id)).plan, 'cloud')
  assert.equal((await app.store.entitlement(user.user_id)).interval, 'month')
  assert.equal((await app.store.entitlement(user.user_id)).until_at, 0)
  const again = await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': sign(payload), 'content-type': 'application/json' }, body: payload,
  }))
  assert.equal((await again.json()).duplicate, true)
  const updated = JSON.stringify({
    id: 'evt_2', type: 'customer.subscription.updated',
    data: { object: { id: 'sub_1', customer: 'cus_1', status: 'past_due', metadata: { user_id: user.user_id, plan_id: 'cloud' }, items: { data: [{ current_period_end: 1800000000, price: { id: 'price_test_cloud', recurring: { interval: 'year' } } }] } } },
  })
  await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': sign(updated), 'content-type': 'application/json' }, body: updated,
  }))
  assert.equal((await app.store.entitlement(user.user_id)).status, 'past_due')
  assert.equal((await app.store.entitlement(user.user_id)).interval, 'year')
  // What is not paid for ends now, though Stripe has begun the next period.
  assert.equal((await app.store.entitlement(user.user_id)).until_at, Date.parse('2026-12-30T12:00:00Z') / 1000)
  const older = JSON.stringify({
    id: 'evt_3', type: 'customer.subscription.updated',
    data: { object: { id: 'sub_1', customer: 'cus_1', status: 'active', current_period_end: 1900000000, metadata: { user_id: user.user_id, plan_id: 'cloud' }, items: { data: [{ price: { id: 'price_test_cloud', recurring: { interval: 'year' } } }] } } },
  })
  await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': sign(older), 'content-type': 'application/json' }, body: older,
  }))
  assert.equal((await app.store.entitlement(user.user_id)).until_at, 1900000000)
})

test('auth and device-code endpoints rate-limit a single address', async () => {
  const app = world()
  let last
  for (let i = 0; i < 11; i++) last = await app.deviceStart(req('/api/auth/device/start', { method: 'POST' }))
  assert.equal(last.status, 429)
  assert.equal(last.headers.get('retry-after'), '60')
})

test('a plan quota is the number of repositories the pricing file includes', () => {
  const file = JSON.parse(readFileSync(new URL('./pricing.json', import.meta.url), 'utf8'))
  const loaded = loadPricing({ env: {}, read: () => JSON.stringify(file) })
  assert.equal(loaded.plans.find(plan => plan.id === 'pro').quotas.factories, 5)
  assert.equal(loaded.plans.find(plan => plan.id === 'team').quotas.factories, 20)
  assert.equal(file.plans.find(plan => plan.id === 'pro').included.linked_repos, 5)
})

test('GET /api/auth/session matches the cloud contract', async () => {
  const app = world()
  const sessionGet = session(app.options)
  const signedOut = await sessionGet(req('/api/auth/session'))
  assert.equal(signedOut.status, 401)
  assert.deepEqual(await signedOut.json(), { error: 'signed_out' })
  const jar = await signIn(app)
  const signedIn = await sessionGet(req('/api/auth/session', { headers: { cookie: cookieHeader(jar) } }))
  assert.equal(signedIn.status, 200)
  const body = await signedIn.json()
  assert.equal(typeof body.user.id, 'string')
  assert.match(body.user.id, /^usr_/)
  assert.equal(body.user.github_id, 42)
  assert.equal(body.user.login, 'octocat')
  assert.equal(body.user.name, 'Octocat')
  assert.equal(body.entitlement.status, 'none')
  assert.equal(body.entitlement.plan, '')
  assert.equal(body.entitlement.until, 0)
  assert.equal(body.entitlement.interval, '')
  const user = await app.store.userByGithub('42')
  await app.store.saveEntitlement({ user_id: user.user_id, plan: 'cloud', status: 'active', until_at: 0, interval: 'month' })
  const paid = await (await sessionGet(req('/api/auth/session', { headers: { cookie: cookieHeader(jar) } }))).json()
  assert.deepEqual(paid.entitlement, { plan: 'cloud', status: 'active', until: 0, interval: 'month' })
})
