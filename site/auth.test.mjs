import test from 'node:test'
import assert from 'node:assert/strict'
import { createHash, createHmac, pbkdf2Sync, randomBytes, timingSafeEqual } from 'node:crypto'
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
import { openStore } from './lib/store.mjs'
import { createServer } from 'node:net'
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
  STRIPE_SECRET_KEY: 'sk_test_aaaaaaaa', STRIPE_WEBHOOK_SECRET: 'whsec_test_aaaaaaaa',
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

test('webhook signatures, entitlement updates and duplicate events', async () => {
  const app = world()
  await signIn(app)
  const user = await app.store.userByGithub('42')
  const payload = JSON.stringify({
    id: 'evt_1', type: 'checkout.session.completed',
    data: { object: { client_reference_id: user.user_id, customer: 'cus_1', subscription: 'sub_1', metadata: { user_id: user.user_id, plan_id: 'cloud' } } },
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
  const again = await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': sign(payload), 'content-type': 'application/json' }, body: payload,
  }))
  assert.equal((await again.json()).duplicate, true)
  const updated = JSON.stringify({
    id: 'evt_2', type: 'customer.subscription.updated',
    data: { object: { id: 'sub_1', customer: 'cus_1', status: 'past_due', metadata: { user_id: user.user_id, plan_id: 'cloud' }, items: { data: [{ price: { id: 'price_test_cloud' } }] } } },
  })
  await app.webhook(req('/api/billing/webhook', {
    method: 'POST', headers: { 'stripe-signature': sign(updated), 'content-type': 'application/json' }, body: updated,
  }))
  assert.equal((await app.store.entitlement(user.user_id)).status, 'past_due')
})

test('auth and device-code endpoints rate-limit a single address', async () => {
  const app = world()
  let last
  for (let i = 0; i < 11; i++) last = await app.deviceStart(req('/api/auth/device/start', { method: 'POST' }))
  assert.equal(last.status, 429)
  assert.equal(last.headers.get('retry-after'), '60')
})

test('checkout reads the Stripe price env vars named in site/pricing.json', async () => {
  const file = JSON.parse(readFileSync(new URL('./pricing.json', import.meta.url), 'utf8'))
  const priced = {
    ...env,
    STRIPE_PRICE_PRO_MONTHLY: 'price_pro_month',
    STRIPE_PRICE_PRO_ANNUAL: 'price_pro_year',
    STRIPE_PRICE_TEAM_MONTHLY: 'price_team_month',
    STRIPE_PRICE_TEAM_ANNUAL: 'price_team_year',
  }
  const loaded = loadPricing({ env: priced, pricing: undefined, read: () => JSON.stringify(file) })
  const pro = loaded.plans.find(plan => plan.id === 'pro')
  assert.equal(pro.stripePriceId, 'price_pro_month')
  assert.equal(pro.stripePriceIdAnnual, 'price_pro_year')
  assert.equal(file.plans.find(plan => plan.id === 'pro').stripe_price_monthly_env, 'STRIPE_PRICE_PRO_MONTHLY')
  const calls = []
  const stripe = async (url, options) => {
    calls.push(String(options.body))
    return Response.json({ url: 'https://checkout.stripe.com/c/pay/cs_test' })
  }
  const store = memoryStore()
  const options = { env: priced, store, fetcher: stripe, now: () => Date.parse('2026-12-30T12:00:00Z'), read: () => JSON.stringify(file) }
  const app = {
    options, store,
    github: github(options), callback: callback(options), account: account(options), checkout: checkout(options),
  }
  const jar = await signIn(app)
  app.options.fetcher = stripe
  const me = await (await app.account(req('/api/account', { headers: { cookie: cookieHeader(jar) } }))).json()
  const started = await app.checkout(req('/api/billing/checkout', {
    method: 'POST',
    headers: { cookie: cookieHeader(jar), 'content-type': 'application/json', 'x-csrf-token': me.csrf },
    body: { plan: 'pro', csrf: me.csrf },
  }))
  assert.equal(started.status, 200)
  assert.match(calls[0], /price_pro_month/)
  assert.doesNotMatch(JSON.stringify(file), /price_pro_month/)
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

function i32(n) { const b = Buffer.alloc(4); b.writeInt32BE(n); return b }
function cstr(s) { return Buffer.concat([Buffer.from(s), Buffer.from([0])]) }
function msg(type, body) { return Buffer.concat([Buffer.from(type), i32(body.length + 4), body]) }

async function fakePostgres({ user, password }) {
  const server = createServer(socket => {
    let buf = Buffer.alloc(0)
    let step = 'startup'
    const nonce = randomBytes(18).toString('base64url')
    const salt = randomBytes(16)
    const iterations = 4096
    let clientFirstBare = ''
    let serverFirst = ''
    const send = data => socket.write(data)
    const ready = () => send(msg('Z', Buffer.from('I')))
    socket.on('data', chunk => {
      buf = Buffer.concat([buf, chunk])
      while (buf.length >= (step === 'startup' ? 8 : 5)) {
        if (step === 'startup') {
          const len = buf.readInt32BE(0)
          if (buf.length < len) return
          const code = buf.readInt32BE(4)
          buf = buf.subarray(len)
          if (code === 80877103) { send(Buffer.from('N')); continue }
          step = 'auth'
          const mechanisms = Buffer.concat([cstr('SCRAM-SHA-256'), Buffer.from([0])])
          send(msg('R', Buffer.concat([i32(10), mechanisms])))
          continue
        }
        const type = String.fromCharCode(buf[0])
        const len = buf.readInt32BE(1)
        if (buf.length < 1 + len) return
        const body = buf.subarray(5, 1 + len)
        buf = buf.subarray(1 + len)
        if (type === 'p' && step === 'auth') {
          let text
          if (!clientFirstBare) {
            const mechEnd = body.indexOf(0)
            const size = body.readInt32BE(mechEnd + 1)
            text = body.subarray(mechEnd + 5, mechEnd + 5 + size).toString('utf8')
            clientFirstBare = text.replace(/^n,,/, '')
            const clientNonce = /r=([^,]+)/.exec(clientFirstBare)[1]
            serverFirst = `r=${clientNonce}${nonce},s=${salt.toString('base64')},i=${iterations}`
            send(msg('R', Buffer.concat([i32(11), Buffer.from(serverFirst)])))
          } else {
            text = body.toString('utf8')
            const proof = /p=([^,]+)/.exec(text)[1]
            const without = text.replace(/,p=[^,]+$/, '')
            const salted = pbkdf2Sync(password, salt, iterations, 32, 'sha256')
            const clientKey = createHmac('sha256', salted).update('Client Key').digest()
            const stored = createHash('sha256').update(clientKey).digest()
            const auth = `${clientFirstBare},${serverFirst},${without}`
            const sig = createHmac('sha256', stored).update(auth).digest()
            const expect = Buffer.alloc(clientKey.length)
            for (let i = 0; i < clientKey.length; i++) expect[i] = clientKey[i] ^ sig[i]
            const got = Buffer.from(proof, 'base64')
            if (got.length !== expect.length || !timingSafeEqual(got, expect)) { socket.end(); return }
            const serverKey = createHmac('sha256', salted).update('Server Key').digest()
            const serverSig = createHmac('sha256', serverKey).update(auth).digest()
            send(msg('R', Buffer.concat([i32(12), Buffer.from('v=' + serverSig.toString('base64'))])))
            send(msg('R', i32(0)))
            send(msg('S', Buffer.concat([cstr('client_encoding'), cstr('UTF8')])))
            ready()
            step = 'ready'
          }
          continue
        }
        if (type === 'P') {
          send(msg('1', Buffer.alloc(0)))
          continue
        }
        if (type === 'B') { send(msg('2', Buffer.alloc(0))); continue }
        if (type === 'D') { send(msg('n', Buffer.alloc(0))); continue }
        if (type === 'E') {
          const name = cstr('login')
          const desc = Buffer.concat([
            Buffer.from([0, 1]), name, i32(0), Buffer.from([0, 0]), i32(25), Buffer.from([0, 0]), i32(-1), Buffer.from([0, 0]),
          ])
          send(msg('T', desc))
          const value = Buffer.from('octocat')
          send(msg('D', Buffer.concat([Buffer.from([0, 1]), i32(value.length), value])))
          send(msg('C', cstr('SELECT 1')))
          continue
        }
        if (type === 'S') { ready(); continue }
        if (type === 'X') { socket.end(); return }
      }
    })
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  const { port } = server.address()
  return { server, port, url: `postgresql://${user}:${password}@127.0.0.1:${port}/spool?sslmode=disable` }
}

test('account store talks Postgres, including a Supabase-style pooled URL', async () => {
  const fake = await fakePostgres({ user: 'postgres.project', password: 'pool-secret' })
  const calls = []
  try {
    const store = openStore({
      env: { DATABASE_URL: fake.url },
      fetcher: async url => { calls.push(String(url)); throw new Error('http store') },
    })
    assert.equal(store.kind, 'postgres')
    await store.ready()
    const row = await store.userByGithub('42')
    assert.equal(row.login, 'octocat')
    assert.equal(calls.length, 0)
    const pooled = openStore({
      env: { DATABASE_URL: 'postgresql://postgres.project:pool-secret@aws-0-us-east-1.pooler.supabase.com:6543/postgres' },
      fetcher: async url => { calls.push(String(url)); throw new Error('http store') },
    })
    assert.equal(pooled.kind, 'postgres')
    store.close()
  } finally {
    fake.server.close()
  }
})
