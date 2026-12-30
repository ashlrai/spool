import test from 'node:test'
import assert from 'node:assert/strict'
import { handler as account } from '../account.mjs'
import { sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'

const origin = 'https://spoolsf.com'
const env = { SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa' }

function request(token, path = '/api/account') {
  return new Request(origin + path, {
    headers: { origin, ...(token ? { cookie: `${sessionCookie}=${token}` } : {}) },
  })
}

async function signedIn(store, userId, login = 'octocat') {
  const token = 'sessioncookievaluefor' + userId
  await store.upsertUser({ user_id: userId, github_id: userId, login, name: 'The Octocat' })
  await store.createSession({
    session_hash: sha256(token),
    user_id: userId,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  return token
}

async function onboarding(store, token, path) {
  const res = await account({ env, store })(request(token, path))
  assert.equal(res.status, 200)
  const { onboarding: state } = await res.json()
  assert.equal(typeof state.explanation, 'string')
  assert.ok(state.explanation.length > 0)
  return state
}

test('onboarding names the next step until the first job runs', async () => {
  const store = memoryStore()
  const token = await signedIn(store, 'usr_new')

  // Without a plan the customer chooses one, whatever the browser says about checkout.
  assert.equal((await onboarding(store, token)).next, 'choose_plan')
  assert.equal((await onboarding(store, token, '/api/account?checkout=success')).next, 'choose_plan')

  await store.saveEntitlement({ user_id: 'usr_new', plan: 'pro', status: 'incomplete' })
  assert.equal((await onboarding(store, token, '/api/account?checkout=success')).next, 'waiting_for_payment')

  await store.saveEntitlement({ user_id: 'usr_new', plan: 'pro', status: 'active' })
  let state = await onboarding(store, token)
  assert.equal(state.next, 'create_factory')
  assert.deepEqual(state.completed, ['sign_in', 'choose_plan'])

  await store.addFactory({ user_id: 'usr_new', factory_id: 'fac_1' })
  state = await onboarding(store, token)
  assert.equal(state.next, 'start_job')
  assert.deepEqual(state.completed, ['sign_in', 'choose_plan', 'create_factory'])

  // A job that has not started yet leaves the customer on the same step.
  await store.saveCheckpoint({ user_id: 'usr_new', factory_id: 'fac_1',
    body: JSON.stringify({ factory_id: 'fac_1', jobs: [{ id: 'job_1', status: 'queued' }], runs: [] }) })
  assert.equal((await onboarding(store, token)).next, 'start_job')

  await store.saveCheckpoint({ user_id: 'usr_new', factory_id: 'fac_1',
    body: JSON.stringify({ factory_id: 'fac_1', jobs: [{ id: 'job_1', status: 'running' }] }) })
  state = await onboarding(store, token)
  assert.equal(state.next, 'complete')
  assert.deepEqual(state.completed, ['sign_in', 'choose_plan', 'create_factory', 'start_job'])
})

test("another user's factory does not advance this user", async () => {
  const store = memoryStore()
  const owner = await signedIn(store, 'usr_owner')
  const other = await signedIn(store, 'usr_other', 'hubot')
  await store.saveEntitlement({ user_id: 'usr_owner', plan: 'pro', status: 'active' })
  await store.saveEntitlement({ user_id: 'usr_other', plan: 'pro', status: 'active' })
  await store.addFactory({ user_id: 'usr_owner', factory_id: 'fac_1' })
  await store.saveCheckpoint({ user_id: 'usr_owner', factory_id: 'fac_1',
    body: JSON.stringify({ factory_id: 'fac_1', runs: [{ id: 'run_1' }] }) })
  assert.equal((await onboarding(store, other)).next, 'create_factory')
  assert.equal((await onboarding(store, owner)).next, 'complete')
})

test('a plan without a hosted factory and a malformed checkpoint keep their steps', async () => {
  const store = memoryStore()
  const token = await signedIn(store, 'usr_local')
  await store.saveEntitlement({ user_id: 'usr_local', plan: 'local', status: 'active' })
  assert.equal((await onboarding(store, token)).next, 'choose_plan')

  await store.saveEntitlement({ user_id: 'usr_local', plan: 'pro', status: 'trialing' })
  await store.addFactory({ user_id: 'usr_local', factory_id: 'fac_1' })
  await store.saveCheckpoint({ user_id: 'usr_local', factory_id: 'fac_1', body: '{not json' })
  assert.equal((await onboarding(store, token)).next, 'start_job')
})
