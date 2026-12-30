import test from 'node:test'
import assert from 'node:assert/strict'
import {GET as resources} from './resources.mjs'
import {useStore} from './state.mjs'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'

const cookie = 'sessioncookievaluefortest'
const user = {user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'}

function signed(path) {
  return new Request(`https://spoolsf.com${path}`, {headers: {cookie: 'spool_session=' + cookie}})
}

async function ready(plan = 'pro', status = 'active') {
  const store = useStore(memoryStore())
  await store.upsertUser(user)
  await store.createSession({
    session_hash: sha256(cookie),
    user_id: user.user_id,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  if (plan) await store.saveEntitlement({user_id: user.user_id, plan, status})
  return store
}

async function factory(store, factory_id, {lease = true, checkpoint} = {}) {
  await store.addFactory({user_id: user.user_id, factory_id, pool_sha256: 'abc'})
  if (lease) await store.takeLease({user_id: user.user_id, factory_id, holder: user.user_id, epoch: 4})
  if (checkpoint !== undefined) await store.saveCheckpoint({user_id: user.user_id, factory_id, body: checkpoint})
}

test('each factory reports what keeps it from being restored, without checkpoint or credential contents', async () => {
  const store = await ready()
  await store.saveGrant({user_id: user.user_id, grant_id: 'gr_plan', scope: 'plan.codex', name: 'Codex', kind: 'plan', ciphertext: 'sealed-secret'})
  await factory(store, 'fac_ok', {checkpoint: '{"factory_id":"fac_ok","jobs":["j1"],"runs":[{"apiKey":"hidden"}]}'})
  await factory(store, 'fac_nocp')
  await factory(store, 'fac_bad', {checkpoint: 'not json {'})

  const response = await resources(signed('/api/cloud/resources'))
  assert.equal(response.status, 200)
  const text = await response.text()
  for (const leaked of ['sealed-secret', 'j1', 'hidden', 'jobs', 'runs']) {
    assert.equal(text.includes(leaked), false, leaked)
  }
  const byId = Object.fromEntries(JSON.parse(text).factories.map(row => [row.factory_id, row]))
  assert.deepEqual(byId.fac_ok.failover, {ready: true, reasons: []})
  assert.deepEqual(byId.fac_nocp.failover, {ready: false, reasons: ['checkpoint_missing']})
  assert.deepEqual(byId.fac_bad.failover, {ready: false, reasons: ['checkpoint_invalid']})

  await store.saveEntitlement({user_id: user.user_id, plan: 'pro', status: 'canceled'})
  const canceled = await (await resources(signed('/api/cloud/resources'))).json()
  assert.equal(canceled.factories.length, 3)
  for (const row of canceled.factories) {
    assert.equal(row.failover.ready, false)
    assert.ok(row.failover.reasons.includes('entitlement_inactive'))
  }
})

test('?readiness=1 puts factories that are not ready first, then by factory id', async () => {
  const store = await ready()
  await factory(store, 'fac_z', {checkpoint: '{"factory_id":"fac_z"}'})
  await factory(store, 'fac_b')
  await factory(store, 'fac_a', {lease: false, checkpoint: '{"factory_id":"fac_a"}'})

  const plain = await (await resources(signed('/api/cloud/resources'))).json()
  assert.deepEqual(plain.factories.map(row => row.factory_id), ['fac_z', 'fac_b', 'fac_a'])
  const sorted = await (await resources(signed('/api/cloud/resources?readiness=1'))).json()
  assert.deepEqual(sorted.factories.map(row => row.factory_id), ['fac_a', 'fac_b', 'fac_z'])
  const byId = Object.fromEntries(sorted.factories.map(row => [row.factory_id, row]))
  assert.deepEqual(byId.fac_a.failover.reasons, ['lease_missing'])
  assert.deepEqual(byId.fac_b.failover.reasons, ['checkpoint_missing'])
})

test('a plan without failover cannot restore, while a legacy checkpoint still counts', async () => {
  const local = await ready('local')
  await factory(local, 'fac_local', {checkpoint: '{"factory_id":"fac_local"}'})
  const off = await (await resources(signed('/api/cloud/resources'))).json()
  assert.deepEqual(off.factories[0].failover, {ready: false, reasons: ['plan_without_failover']})

  const pro = await ready()
  await factory(pro, 'fac_legacy', {checkpoint: '{"plans":[]}'})
  await factory(pro, 'fac_other', {checkpoint: '{"factory_id":"fac_elsewhere"}'})
  const on = await (await resources(signed('/api/cloud/resources'))).json()
  assert.equal(JSON.stringify(on).includes('fac_elsewhere'), false)
  const byId = Object.fromEntries(on.factories.map(row => [row.factory_id, row]))
  assert.deepEqual(byId.fac_legacy.failover, {ready: true, reasons: []})
  assert.deepEqual(byId.fac_other.failover, {ready: false, reasons: ['checkpoint_invalid']})
})
