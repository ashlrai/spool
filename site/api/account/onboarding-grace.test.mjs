import test from 'node:test'
import assert from 'node:assert/strict'
import {handler as account} from '../account.mjs'
import {sessionCookie, sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

const origin = 'https://spoolsf.com'
const env = {SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa'}
const quotas = {factories: 3, runs: 5, seats: 2}
const pricing = {defaultPlan: 'cloud', plans: [{id: 'cloud', name: 'Cloud', quotas}]}

async function signedIn(overrides = {}) {
  const store = memoryStore()
  const token = 'sessioncookievaluefortest'
  await store.upsertUser({user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'})
  await store.createSession({
    session_hash: sha256(token), user_id: 'usr_test', expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  await store.addFactory({user_id: 'usr_test', factory_id: 'one', pool_sha256: 'abc'})
  const merged = {...env, ...overrides}
  const get = () => account({env: merged, store, pricing})(new Request(origin + '/api/account', {
    headers: {origin, cookie: `${sessionCookie}=${token}`},
  }))
  return {store, get}
}

test('a past_due entitlement inside the grace period keeps the onboarding steps', async () => {
  const {store, get} = await signedIn()
  const now = Math.floor(Date.now() / 1000)
  await store.saveEntitlement({user_id: 'usr_test', plan: 'cloud', status: 'past_due', until_at: now - 3600})
  const body = await (await get()).json()
  assert.ok(body.onboarding.completed.includes('choose_plan'))
  assert.equal(body.onboarding.next, 'start_job')
  assert.deepEqual(body.billing_notices.map(notice => notice.kind), ['payment_failed'])

  await store.saveEntitlement({user_id: 'usr_test', plan: 'cloud', status: 'past_due', until_at: now - 4 * 86400})
  const ended = await (await get()).json()
  assert.equal(ended.onboarding.next, 'choose_plan')
})

test('a grace override longer than the failure lets the customer continue onboarding', async () => {
  const {store, get} = await signedIn({SPOOL_PAST_DUE_GRACE_SECONDS: '432000'})
  const now = Math.floor(Date.now() / 1000)
  await store.saveEntitlement({user_id: 'usr_test', plan: 'cloud', status: 'past_due', until_at: now - 4 * 86400})
  const body = await (await get()).json()
  assert.ok(body.onboarding.completed.includes('choose_plan'))
  assert.equal(body.onboarding.next, 'start_job')
})
