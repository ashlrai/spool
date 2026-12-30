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

test('choose=1 says which of the signed-in user\'s resources can take work, expiry first', async () => {
  const store = await ready()
  const now = Date.now() / 1000
  await store.saveGrant({user_id: user.user_id, grant_id: 'gr_plan', scope: 'plan.codex', name: 'Codex', kind: 'plan', last_seen: now, remaining: 5, reset_at: now + 3600, ciphertext: 'sealed-secret'})
  await store.saveGrant({user_id: user.user_id, grant_id: 'gr_desk', scope: 'computer.desk', name: 'Desk', kind: 'computer', last_seen: now})
  await store.saveGrant({user_id: user.user_id, grant_id: 'gr_empty', scope: 'plan.empty', name: 'Drained', kind: 'plan', last_seen: now, remaining: 0})
  await store.saveGrant({user_id: user.user_id, grant_id: 'gr_stale', scope: 'plan.stale', name: 'Zzz', kind: 'plan', last_seen: now - 600})
  await store.saveGrant({user_id: 'usr_other', grant_id: 'gr_other', scope: 'plan.other', name: 'Other', kind: 'plan', last_seen: now})

  const response = await resources(signed('/api/cloud/resources?choose=1'))
  assert.equal(response.status, 200)
  const text = await response.text()
  assert.equal(text.includes('sealed-secret'), false)
  assert.equal(text.includes('gr_other'), false)
  const body = JSON.parse(text)
  assert.equal(body.resources.length, 4)
  assert.ok(Array.isArray(body.factories))
  assert.deepEqual(body.choice.recommended, [
    {id: 'gr_plan', kind: 'plan', provider: 'codex', reset_at: now + 3600},
    {id: 'gr_desk', kind: 'computer', provider: 'desk', reset_at: null},
  ])
  assert.deepEqual(body.choice.unavailable, [
    {id: 'gr_empty', reason: 'exhausted'},
    {id: 'gr_stale', reason: 'silent'},
  ])

  const plain = await (await resources(signed('/api/cloud/resources'))).json()
  assert.equal('choice' in plain, false)
})
