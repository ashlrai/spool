import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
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
  assert.equal(usage.projection.total_cents, 2900 + 1200)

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
