import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './entitlements.mjs'

const url = origin + '/api/account/entitlements'
const at = text => Date.parse(text) / 1000
// 365 days from March 1, 2026. This is the middle of them.
const end = at('2027-03-01T00:00:00Z')
const middle = at('2026-08-30T12:00:00Z')
const pro = { user_id: 'u1', plan: 'pro', status: 'active', interval: 'year', until_at: end }

async function customer(row, seconds = middle) {
  const store = memoryStore()
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: seconds + 3600 })
  await store.saveEntitlement({ ...pro, ...row })
  const options = { store, now: () => seconds * 1000, env: { SESSION_SECRET: randomToken() } }
  const ask = async query => {
    const response = await handler(options)(new Request(url + query, {
      headers: { cookie: sessionCookie + '=' + token },
    }))
    return { status: response.status, body: await response.json() }
  }
  const quote = async query => {
    const { status, body } = await ask(query)
    assert.equal(status, 200, JSON.stringify(body))
    return body.quote
  }
  const money = async query => {
    const { credit_cents, charge_cents, due_cents } = await quote(query)
    return [credit_cents, charge_cents, due_cents]
  }
  return { store, options, ask, quote, money }
}

test('halfway through a year, a larger plan costs half of each annual price', async () => {
  const { store, quote } = await customer()
  const before = await store.entitlement('u1')
  assert.deepEqual(await quote('?quote=team&seats=2'), {
    plan: 'team', seats: 2, period_end: end, estimate: true, interval: 'year',
    credit_cents: 14500, charge_cents: 39000, due_cents: 24500,
  })
  assert.deepEqual(await store.entitlement('u1'), before)
})

test('a smaller plan leaves a credit, and the paid seats count', async () => {
  const { money } = await customer({ plan: 'team', seats: 3 })
  assert.deepEqual(await money('?quote=pro'), [58500, 14500, -44000])
  assert.deepEqual(await money('?quote=team&seats=5'), [58500, 97500, 39000])
})

test('a fifth of the year left costs a fifth', async () => {
  const { money } = await customer({}, end - 73 * 86400)
  assert.deepEqual(await money('?quote=team'), [5800, 15600, 9800])
})

test('a year with a leap day in it has 366 days', async () => {
  const { money } = await customer({ until_at: at('2028-03-01T00:00:00Z') }, at('2027-08-31T00:00:00Z'))
  assert.deepEqual(await money('?quote=team'), [14500, 39000, 24500])
})

test('the year of a period that ends in or after February starts on the right day', async () => {
  for (const [until, start] of [
    ['2028-02-29T17:30:45Z', '2027-02-28T17:30:45Z'],
    ['2029-02-28T17:30:45Z', '2028-02-28T17:30:45Z'],
    ['2028-02-28T00:00:00Z', '2027-02-28T00:00:00Z'],
    ['2028-03-01T00:00:00Z', '2027-03-01T00:00:00Z'],
  ]) {
    const row = { until_at: at(until) }
    const first = await customer(row, at(start))
    assert.deepEqual(await first.money('?quote=team'), [29000, 78000, 49000], until)
    for (const outside of [at(start) - 1, at(until)]) {
      const { ask } = await customer(row, outside)
      assert.deepEqual(await ask('?quote=team'), { status: 409, body: { error: 'period_unknown' } }, until)
    }
  }
})

test('half a cent rounds to even', async () => {
  const { options, money } = await customer()
  options.pricing = { plans: [
    { id: 'pro', monthly_usd: 2, annual_usd: 19.99 },
    { id: 'basic', checkout: true, monthly_usd: 1, annual_usd: 1.09 },
  ] }
  assert.deepEqual(await money('?quote=basic'), [1000, 54, -946])
})

test('a plan without an annual price is refused, and a broken price is unavailable', async () => {
  const { options, ask } = await customer()
  const plans = (current, target) => ({ plans: [
    { id: 'pro', monthly_usd: 29, ...current },
    { id: 'team', checkout: true, monthly_usd: 39, ...target },
  ] })
  const good = { annual_usd: 290 }
  for (const none of [{}, { annual_usd: null }]) {
    for (const pricing of [plans(good, none), plans(none, good)]) {
      options.pricing = pricing
      assert.deepEqual(await ask('?quote=team'), { status: 409, body: { error: 'annual_subscription' } })
    }
  }
  for (const bad of [{ annual_usd: -1 }, { annual_usd: '290' }]) {
    for (const pricing of [plans(good, bad), plans(bad, good)]) {
      options.pricing = pricing
      assert.equal((await ask('?quote=team')).status, 503)
    }
  }
})

test('a past due annual subscriber gets no quote, and a monthly quote is as before', async () => {
  const late = await customer({ status: 'past_due' })
  assert.deepEqual(await late.ask('?quote=team'), { status: 409, body: { error: 'no_subscription' } })
  const monthly = await customer({ interval: 'month' }, at('2027-02-15T00:00:00Z'))
  assert.deepEqual(await monthly.quote('?quote=team&seats=2'), {
    plan: 'team', seats: 2, period_end: end, estimate: true,
    credit_cents: 1450, charge_cents: 3900, due_cents: 2450,
  })
})
