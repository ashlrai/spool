import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore, openStore } from '../../lib/store.mjs'
import { handler } from './usage.mjs'

const url = origin + '/api/billing/usage'
const record = { user_id: 'u1', meter: 'agent_run', period: '2028-02', sequence: 0, units: 100 }

async function setup(plan = 'pro') {
  const store = memoryStore()
  const env = { SESSION_SECRET: randomToken(), SPOOL_METER_TOKEN: randomToken() }
  const now = () => Date.parse('2028-02-15T12:00:00Z') // Halfway through a leap February.
  const sessions = [randomToken(), randomToken()]
  for (const [index, token] of sessions.entries()) {
    const user_id = 'u' + (index + 1)
    await store.upsertUser({ user_id, github_id: index + 1, login: user_id })
    await store.createSession({ user_id, session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
    await store.saveEntitlement({ user_id, plan, status: 'active' })
  }
  const options = { store, env, now, fetcher: () => assert.fail('Usage never calls Stripe') }
  const serve = handler(options)
  const customer = { cookie: sessionCookie + '=' + sessions[0] }
  const other = { cookie: sessionCookie + '=' + sessions[1] }
  const server = { authorization: 'Bearer ' + env.SPOOL_METER_TOKEN }
  const post = (records, headers = server) => serve(new Request(url, {
    method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify({ records }),
  }))
  const get = (headers = customer, query = '') => serve(new Request(url + query, { headers }))
  return { post, get, customer, other, server, sessions, options }
}

test('a retry counts once, and only the signed-in customer sees this month’s usage', async () => {
  const { post, get, other } = await setup()
  const batch = [record, { ...record, sequence: 1, units: 150 }, { ...record, period: '2028-01' }]
  const first = await post(batch)
  assert.equal(first.status, 200)
  assert.deepEqual(await first.json(), { inserted: 3, duplicates: 0 })
  const again = await post(batch)
  assert.equal(again.status, 200)
  assert.deepEqual(await again.json(), { inserted: 0, duplicates: 3 })
  assert.equal((await post([{ ...record, sequence: 2 }, { ...record, units: 1 }])).status, 409)

  const response = await get()
  assert.equal(response.status, 200)
  assert.equal(response.headers.get('cache-control'), 'no-store')
  const usage = await response.json()
  assert.equal(usage.period, '2028-02')
  assert.deepEqual(usage.meters.agent_run, { used: 250, included: 200, extra: 50, overage_cents: 600 })
  assert.equal(usage.overage_cents, 600)
  assert.deepEqual(usage.alerts, [50, 80, 100].map(percent => ({ kind: 'included', meter: 'agent_run', percent })))
  assert.equal(usage.projection.is_projection, true)
  // Half the month brought 250 runs. The other half brings as many, and nothing of the plan is left then.
  assert.equal(usage.projection.total_cents, 2900 + (500 - 200) * 12)

  const separate = await (await get(other, '?user_id=u1')).json()
  assert.ok(Object.values(separate.meters).every(meter => meter.used === 0))
  assert.deepEqual(separate.alerts, [])
})

test('only the control plane can write and only web sessions can read', async () => {
  const { get, post, customer, sessions, server, options } = await setup()
  assert.equal((await get({})).status, 401)
  assert.equal((await get(server)).status, 401)
  assert.equal((await get({ authorization: 'Bearer ' + sessions[0] })).status, 401)
  assert.equal((await post([record], customer)).status, 401)
  assert.equal((await post([record], { authorization: 'Bearer ' + sessions[0] })).status, 401)
  options.env.SPOOL_METER_TOKEN = 'x'.repeat(31)
  assert.equal((await post([record])).status, 503)
  delete options.env.SPOOL_METER_TOKEN
  assert.equal((await post([record])).status, 503)
  assert.equal((await (await get()).json()).meters.agent_run.used, 0)
})

test('invalid rows, missing users and conflicting rows reject the whole batch', async () => {
  const { post, get } = await setup()
  for (const invalid of [
    { meter: 'other' }, { period: '2028-00' }, { period: '2028-13' }, { period: '2028-2' },
    { sequence: -1 }, { sequence: 0.5 }, { sequence: Number.MAX_SAFE_INTEGER + 1 },
    { units: -1 }, { units: '1' }, { units: Number.MAX_SAFE_INTEGER + 1 }, { user_id: 'missing' },
  ]) {
    assert.equal((await post([record, { ...record, sequence: 1, ...invalid }])).status, 400)
  }
  assert.equal((await post(Array(101).fill(record))).status, 400)
  assert.equal((await post([record, { ...record, units: 0 }])).status, 409)
  assert.equal((await (await get()).json()).meters.agent_run.used, 0)
})

test('concurrent deliveries and duplicates within a batch share the same key', async () => {
  const { post, get } = await setup()
  const batch = Array.from({ length: 100 }, (_, sequence) => ({ ...record, sequence, units: 1 }))
  const both = await Promise.all([post(batch), post(batch)])
  const counts = await Promise.all(both.map(response => response.json()))
  assert.deepEqual(counts.map(row => row.inserted).sort(), [0, 100])
  const zero = { ...record, sequence: Number.MAX_SAFE_INTEGER, units: 0 }
  assert.deepEqual(await (await post([zero, zero])).json(), { inserted: 1, duplicates: 1 })
  assert.equal((await post([{ ...zero, units: 1 }])).status, 409)
  const usage = await (await get()).json()
  assert.equal(usage.meters.agent_run.used, 100)
  assert.deepEqual(usage.alerts.map(alert => alert.percent), [50])
})

test('Team uses its minimum seats and reports outcomes without pricing them', async () => {
  const { post, get } = await setup('team')
  const response = await post([
    { ...record, units: 640 },
    { ...record, meter: 'hosted_factory_hour', units: 1461 },
    { ...record, meter: 'verified_outcome', units: 30 },
  ])
  assert.equal(response.status, 200)
  const { seats, seats_estimated, meters, alerts, overage_cents, projection } = await (await get()).json()
  assert.equal(seats, 2)
  assert.equal(seats_estimated, true)
  assert.equal(meters.hosted_factory_hour.included, 1460)
  assert.equal(meters.agent_run.included, 800)
  assert.equal(meters.compute_minute.included, 16000)
  assert.deepEqual(alerts.filter(row => row.meter === 'agent_run').map(row => row.percent), [50, 80])
  assert.equal(meters.verified_outcome.used, 30)
  assert.equal(meters.verified_outcome.overage_cents, 0)
  assert.equal(overage_cents, 8)
  assert.equal(projection.total_cents, 3900 * 2 + (2 * 1461 - 1460) * 8 + (2 * 640 - 800) * 12)
})

test('pay as you go keeps fractional cents until totaling and unlimited usage has no extra units', async () => {
  const { post, get, options } = await setup('payg')
  await post([{ ...record, meter: 'compute_minute', units: 5 }, { ...record, units: 1 }])
  const payg = await (await get()).json()
  assert.equal(payg.overage_cents, 6 + 15)
  assert.deepEqual(payg.alerts, [])
  await options.store.saveEntitlement({ user_id: 'u1', plan: 'enterprise', status: 'active' })
  const unlimited = await (await get()).json()
  assert.deepEqual(unlimited.meters.compute_minute, { used: 5, included: null, extra: 0, overage_cents: 0 })
  assert.deepEqual(unlimited.alerts, [])
  assert.equal(unlimited.overage_cents, 0)
})

test('usage follows file and inline pricing overrides, including at the start of a UTC month', async () => {
  const { post, get, options } = await setup()
  const included = { hosted_factory_hours: 10, agent_runs: 90, compute_minutes: 20 }
  const plans = [{ id: 'pro', name: 'Pro', monthly_usd: 3, included }]
  options.env.SPOOL_PRICING_FILE = 'custom.json'
  options.read = file => {
    assert.equal(file, 'custom.json')
    return JSON.stringify({ plans, overage_usd: { agent_run: 0.05 } })
  }
  options.now = () => Date.parse('2028-02-01T00:00:00Z')
  await post([record])
  const fromFile = await (await get()).json()
  assert.equal(fromFile.overage_cents, 50)
  // A month that has just begun counts as a day old: 100 runs on each of its 29 days.
  assert.equal(fromFile.projection.total_cents, 300 + (29 * 100 - 90) * 5)
  options.env.SPOOL_PRICING = JSON.stringify({ plans, overage_usd: { agent_run: 0.02 } })
  assert.equal((await (await get()).json()).overage_cents, 20)
  options.env.SPOOL_PRICING = '{'
  assert.equal((await get()).status, 503)
})

test('the database retries only rows still missing after a competing insert', async () => {
  const env = { DATABASE_URL: 'postgres://example.neon.tech/test' }
  const inserts = []
  const store = openStore({ env, fetcher: async (_, { body }) => {
    const { query, params } = JSON.parse(body)
    if (query.startsWith('INSERT INTO meters')) {
      inserts.push(JSON.parse(params[0]))
      if (inserts.length === 1) return new Response('', { status: 409 })
      return Response.json({ rows: [] })
    }
    const winner = { ...record, sequence: '0', units: '100', known: 'u1' }
    return Response.json({ rows: inserts.length ? [winner] : [] })
  } })
  const next = { ...record, sequence: 1 }
  assert.deepEqual(await store.recordUsage([record, next]), { inserted: 1, duplicates: 1 })
  assert.deepEqual(await store.recordUsage([{ ...record, units: 99 }]), { error: 'conflict' })
  assert.deepEqual(inserts, [[record, next], [next]])
})

test('the use goes on at its pace, also before the plan is used up and after it', async () => {
  // 25 runs a day in a month of 29 days are 725, and the plan includes 200.
  for (const day of [1, 4, 8, 9, 14]) {
    const { post, get, options } = await setup()
    options.now = () => Date.UTC(2028, 1, 1 + day)
    await post([{ ...record, units: 25 * day }])
    const { projection } = await (await get()).json()
    assert.equal(projection.total_cents, 2900 + (725 - 200) * 12, `after ${day} days`)
  }
})
