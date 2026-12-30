import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './entitlements.mjs'

const url = origin + '/api/account/entitlements'
const midpoint = Date.parse('2027-02-15T00:00:00Z')
const pro = {
  user_id: 'u1', plan: 'pro', status: 'active', interval: 'month',
  until_at: Date.parse('2027-03-01T00:00:00Z') / 1000,
}

async function signedIn(at = midpoint) {
  const store = memoryStore()
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: at / 1000 + 3600 })
  const options = { store, now: () => at, env: { SESSION_SECRET: randomToken() } }
  const serve = handler(options)
  const headers = { cookie: sessionCookie + '=' + token }
  const request = query => serve(new Request(url + query, { headers }))
  const get = async query => {
    const response = await request(query)
    assert.equal(response.status, 200)
    return response.json()
  }
  return { store, options, request, get }
}

test('halfway through February, a quote for two Team seats keeps the Pro entitlement intact', async () => {
  const { store, request, get } = await signedIn()
  await store.saveEntitlement(pro)
  const before = await store.entitlement('u1')
  const ordinary = await get('')
  assert.equal('quote' in ordinary, false)
  assert.deepEqual(await get('?quote=team&seats=2'), {
    ...ordinary,
    quote: {
      plan: 'team', seats: 2, period_end: pro.until_at, estimate: true,
      credit_cents: 1450, charge_cents: 3900, due_cents: 2450,
    },
  })
  assert.equal((await request('?quote=team&seats=1')).status, 400)
  assert.deepEqual(await store.entitlement('u1'), before)
})

test('a signed-in customer without a subscription cannot get a quote', async () => {
  const { store, options, request } = await signedIn()
  assert.equal((await handler(options)(new Request(url + '?quote=team'))).status, 401)
  await store.saveEntitlement({ ...pro, user_id: 'u2' })
  const response = await request('?quote=team&user_id=u2')
  assert.equal(response.status, 409)
  assert.deepEqual(await response.json(), { error: 'no_subscription' })
})

test('quotes require a checkout plan and accept only its seat range', async () => {
  const { store, request, get } = await signedIn()
  await store.saveEntitlement(pro)
  for (const query of [
    'quote=', 'quote=missing', 'quote=local', 'quote=team&compare=1', 'quote=pro&seats=2',
    'quote=team&seats=', 'quote=team&seats=2.5', 'quote=team&seats=2e2', 'quote=team&seats=1001',
  ]) assert.equal((await request('?' + query)).status, 400, query)
  assert.equal((await get('?quote=pro')).quote.seats, 1)
  assert.equal((await get('?quote=team&compare=0')).quote.seats, 2)
  assert.equal((await get('?quote=team&seats=1000')).quote.charge_cents, 1950000)
})

test('quotes explain when a subscription cannot be prorated', async () => {
  const { store, request } = await signedIn()
  for (const [changes, error] of [
    [{ status: 'past_due' }, 'no_subscription'],
    [{ plan: 'payg' }, 'no_subscription'],
    [{ plan: 'enterprise' }, 'no_subscription'],
    [{ interval: 'year' }, 'annual_subscription'],
    [{ plan: 'team' }, 'seats_unknown'],
    [{ until_at: 0 }, 'period_unknown'],
    [{ until_at: midpoint / 1000 }, 'period_unknown'],
    [{ until_at: Date.parse('2027-03-15T00:00:01Z') / 1000 }, 'period_unknown'],
  ]) {
    await store.saveEntitlement({ ...pro, ...changes })
    const response = await request('?quote=pro')
    assert.equal(response.status, 409)
    assert.deepEqual(await response.json(), { error })
  }
})

test('a trial ending on March 31 starts on the last day of February at the same UTC time', async () => {
  const { store, get } = await signedIn(Date.parse('2028-02-29T17:30:45Z'))
  await store.saveEntitlement({ ...pro, status: 'trialing', until_at: Date.parse('2028-03-31T17:30:45Z') / 1000 })
  const { quote } = await get('?quote=team')
  assert.equal(quote.credit_cents, 2900)
  assert.equal(quote.charge_cents, 7800)
})

test('quotes prefer injected pricing, then inline, file and bundled prices', async () => {
  const { store, options, get, request } = await signedIn()
  await store.saveEntitlement(pro)
  const pricing = price => ({ plans: [
    { id: 'pro', name: 'Pro', monthly_usd: 29 },
    { id: 'team', checkout: true, per_seat: true, min_seats: 3, monthly_usd: price },
  ] })
  const charge = async () => (await get('?quote=team')).quote.charge_cents
  options.pricing = pricing(10)
  options.env.SPOOL_PRICING = JSON.stringify(pricing(20))
  options.env.SPOOL_PRICING_FILE = 'prices.json'
  options.read = file => {
    assert.equal(file, 'prices.json')
    return JSON.stringify(pricing(30))
  }
  assert.equal(await charge(), 1500)
  delete options.pricing
  assert.equal(await charge(), 3000)
  delete options.env.SPOOL_PRICING
  assert.equal(await charge(), 4500)
  options.env.SPOOL_PRICING = '{'
  assert.equal(await charge(), 4500)
  options.read = () => { throw new Error('No pricing file') }
  assert.equal(await charge(), 3900)
  options.env.SPOOL_PRICING = '{}'
  assert.equal((await request('?quote=team')).status, 503)
})

test('a cheaper plan yields a credit after rounding each half cent to even', async () => {
  const { store, options, get, request } = await signedIn()
  await store.saveEntitlement(pro)
  options.pricing = { plans: [
    { id: 'pro', monthly_usd: 19.99 },
    { id: 'basic', monthly_usd: 1.09, checkout: true },
  ] }
  assert.equal((await request('?quote=pro')).status, 400)
  const { quote } = await get('?quote=basic')
  assert.equal(quote.credit_cents, 1000)
  assert.equal(quote.charge_cents, 54)
  assert.equal(quote.due_cents, -946)
})
