import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './entitlements.mjs'

const url = origin + '/api/account/entitlements'
const now = () => Date.parse('2028-02-01T00:00:00Z')
const run = { user_id: 'u1', meter: 'agent_run', period: '2028-02', sequence: 0, units: 4000 }

async function signedIn() {
  const store = memoryStore()
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active' })
  const options = { store, now, env: { SESSION_SECRET: randomToken() } }
  const serve = handler(options)
  const headers = { cookie: sessionCookie + '=' + token }
  const get = async (query = '?compare=1') => {
    const response = await serve(new Request(url + query, { headers }))
    assert.equal(response.status, 200)
    return response.json()
  }
  return { store, options, get }
}

test('compare ranks checkout plans for only the signed-in customer’s current UTC month', async () => {
  const { store, options, get } = await signedIn()
  await store.upsertUser({ user_id: 'u2', github_id: '2', login: 'u2' })
  await store.recordUsage([run, { ...run, period: '2028-01' }, { ...run, user_id: 'u2', units: 9000 }])
  for (let i = 0; i < 6; i++) await store.addFactory({ user_id: 'u2', factory_id: 'other' + i })

  assert.equal((await handler(options)(new Request(url + '?compare=1'))).status, 401)
  const ordinary = await get('')
  assert.equal(ordinary.planId, 'pro')
  assert.equal('comparison' in ordinary, false)
  assert.deepEqual(await get('?compare=0'), ordinary)

  const { comparison, ...entitlement } = await get('?compare=1&user_id=u2&period=2028-01&agent_run=0&seats=7&linked_repos=9')
  assert.deepEqual(entitlement, ordinary)
  const team = { plan: 'team', seats: 2, seats_estimated: true, plan_usd: 78, usage_usd: 384, outcome_usd: 0, total_usd: 462 }
  const pro = { plan: 'pro', seats: 1, seats_estimated: true, plan_usd: 29, usage_usd: 456, outcome_usd: 0, total_usd: 485 }
  assert.deepEqual(comparison, { estimate: true, estimates: [team, pro], skipped: [] })

  for (let i = 0; i < 5; i++) await store.addFactory({ user_id: 'u1', factory_id: 'repo' + i })
  assert.deepEqual((await get()).comparison, comparison)
  await store.addFactory({ user_id: 'u1', factory_id: 'sixth' })
  assert.deepEqual((await get()).comparison, {
    estimate: true, estimates: [team], skipped: [{ plan: 'pro', reason: 'linked_repos' }],
  })
})
