import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './usage.mjs'

const url = origin + '/api/billing/usage'

async function setup(time = '2027-01-10T00:00:00Z') {
  const store = memoryStore()
  const env = { SESSION_SECRET: randomToken() }
  const now = () => Date.parse(time)
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: 1, login: 'u1' })
  await store.upsertUser({ user_id: 'u2', github_id: 2, login: 'u2' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active', interval: 'month' })
  const runs = { user_id: 'u1', meter: 'agent_run', period: '2026-12', sequence: 0, units: 30 }
  await store.recordUsage([
    runs,
    { ...runs, period: '2027-01', units: 5 },
    { ...runs, user_id: 'u2', units: 99 },
    { ...runs, meter: 'hosted_factory_hour', units: 731 },
  ])
  const serve = handler({ store, env, now, fetcher: () => assert.fail('Usage never calls Stripe') })
  const customer = { cookie: sessionCookie + '=' + token }
  return (query = '', headers = customer) => serve(new Request(url + query, { headers }))
}

test('a completed month estimates only the signed-in customer’s usage and has no projection', async () => {
  const get = await setup()
  const response = await get('?period=2026-12')
  assert.equal(response.status, 200)
  const report = await response.json()
  assert.equal(report.meters.agent_run.used, 30)
  assert.equal(report.period, '2026-12')
  assert.equal(report.past, true)
  assert.equal(report.estimate, true)
  assert.equal(report.projection, null)
  assert.equal(report.overage_cents, 8)
  assert.equal(report.invoice_preview.total_cents, 2900 + 8)
})

test('CSV downloads list each meter in order for the requested or current month', async () => {
  const get = await setup()
  const response = await get('?period=2026-12&format=csv')
  assert.equal(response.status, 200)
  assert.equal(response.headers.get('content-type'), 'text/csv; charset=utf-8')
  assert.equal(response.headers.get('content-disposition'), 'attachment; filename="spool-usage-2026-12.csv"')
  assert.equal(response.headers.get('cache-control'), 'no-store')
  assert.deepEqual((await response.text()).trimEnd().split(/\r?\n/), [
    'period,meter,used,included,extra,overage_cents',
    '2026-12,hosted_factory_hour,731,730,1,8',
    '2026-12,agent_run,30,200,0,0',
    '2026-12,compute_minute,0,4000,0,0',
    '2026-12,verified_outcome,0,,0,0',
  ])
  const current = await get('?format=csv')
  assert.equal(current.headers.get('content-disposition'), 'attachment; filename="spool-usage-2027-01.csv"')
  assert.match(await current.text(), /^2027-01,agent_run,5,200,0,0$/m)
  assert.equal((await get('?period=2026-12&format=csv', {})).status, 401)
})

test('the current month keeps its projection and the oldest available month crosses the year', async () => {
  const get = await setup()
  const current = await (await get()).json()
  assert.equal(current.period, '2027-01')
  assert.equal(current.meters.agent_run.used, 5)
  assert.equal(current.projection.is_projection, true)
  assert.ok(!('past' in current) && !('estimate' in current))
  const january = await (await get('?period=2027-01')).json()
  assert.deepEqual(january, { ...current, past: false, estimate: true })
  const oldest = await (await get('?period=2026-02')).json()
  assert.equal(oldest.period, '2026-02')
  assert.equal(oldest.meters.agent_run.used, 0)
  assert.equal(oldest.projection, null)
})

test('December stops projecting at midnight UTC on January 1', async () => {
  const before = await setup('2026-12-31T23:59:59Z')
  const after = await setup('2027-01-01T00:00:00Z')
  const december = '?period=2026-12'
  assert.equal((await (await before(december)).json()).projection.is_projection, true)
  assert.equal((await (await after(december)).json()).projection, null)
})

test('invalid periods and unsupported formats return 400', async () => {
  const get = await setup()
  for (const period of ['2027-02', '2026-01', '2026-13', 'bad', '2026-00', '2026-2', '']) {
    const response = await get('?period=' + period)
    assert.equal(response.status, 400, period)
    assert.deepEqual(await response.json(), { error: 'Invalid usage period' })
  }
  for (const format of ['json', 'pdf', '']) {
    assert.equal((await get('?format=' + format)).status, 400, format)
  }
  assert.equal((await get('?period=2026-12&period=2027-01')).status, 400)
  assert.equal((await get('?format=csv&format=pdf')).status, 400)
})
