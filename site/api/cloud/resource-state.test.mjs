import test from 'node:test'
import assert from 'node:assert/strict'
import {GET as resources} from './resources.mjs'
import {useStore} from './state.mjs'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'

const cookie = 'sessioncookievaluefortest'
const user = {user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'}
const other = {user_id: 'usr_other', github_id: '2', login: 'hubot', name: 'Hubot'}

function signed(path) {
  return new Request(`https://spoolsf.com${path}`, {headers: {cookie: 'spool_session=' + cookie}})
}

async function ready() {
  const store = useStore(memoryStore())
  await store.upsertUser(user)
  await store.upsertUser(other)
  await store.createSession({
    session_hash: sha256(cookie),
    user_id: user.user_id,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  return store
}

function grant(grant_id, kind, name, extra = {}) {
  return {user_id: user.user_id, grant_id, scope: kind + '.' + name, name, kind, ciphertext: 'sealed', ...extra}
}

test('resources are sorted, never seen is unknown, factories list only the caller', async () => {
  const store = await ready()
  await store.saveGrant(grant('gr_plan_b', 'plan', 'B plan'))
  await store.saveGrant(grant('gr_computer', 'computer', 'Air'))
  await store.saveGrant(grant('gr_plan_a', 'plan', 'A plan', {remaining: 0}))
  await store.addFactory({user_id: user.user_id, factory_id: 'fac_mine', pool_sha256: 'abc'})
  await store.addFactory({user_id: other.user_id, factory_id: 'fac_theirs', pool_sha256: 'def'})
  await store.takeLease({user_id: user.user_id, factory_id: 'fac_mine', holder: user.user_id, epoch: 3})
  await store.saveCheckpoint({user_id: user.user_id, factory_id: 'fac_mine', body: '{"jobs":["j1"]}'})

  const out = await resources(signed('/api/cloud/resources'))
  assert.equal(out.status, 200)
  const text = await out.text()
  assert.equal(text.includes('sealed'), false)
  assert.equal(text.includes('j1'), false)
  const body = JSON.parse(text)
  assert.deepEqual(body.resources.map(row => row.id), ['gr_computer', 'gr_plan_a', 'gr_plan_b'])
  for (const row of body.resources) {
    assert.equal(row.state, 'unknown')
    assert.equal(row.answered, false)
  }
  const byId = Object.fromEntries(body.resources.map(row => [row.id, row]))
  assert.equal(byId.gr_plan_a.remaining, 0)
  assert.equal(byId.gr_plan_b.remaining, 'unknown')
  assert.equal(byId.gr_computer.remaining, 'unknown')
  assert.deepEqual(body.factories, [{factory_id: 'fac_mine', lease_epoch: 3, has_checkpoint: true,
    failover: {ready: false, reasons: ['plan_without_failover']}}])
})

test('a fresh last_seen is answered, an old one is silent', async () => {
  const store = await ready()
  await store.saveGrant(grant('gr_fresh', 'computer', 'Air'))
  await store.saveGrant(grant('gr_old', 'plan', 'Codex'))
  const now = Math.floor(Date.now() / 1000)
  const seen = {gr_fresh: now - 30, gr_old: now - 3600}
  useStore({
    ...store,
    grants: async userId => (await store.grants(userId)).map(row => ({...row, last_seen: seen[row.grant_id]})),
  })

  const body = await (await resources(signed('/api/cloud/resources'))).json()
  const byId = Object.fromEntries(body.resources.map(row => [row.id, row]))
  assert.equal(byId.gr_fresh.state, 'answered')
  assert.equal(byId.gr_fresh.answered, true)
  assert.equal(byId.gr_old.state, 'silent')
  assert.equal(byId.gr_old.answered, false)
})
