import test from 'node:test'
import assert from 'node:assert/strict'
import { handler as account } from '../account.mjs'
import { sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'

const origin = 'https://spoolsf.com'
const env = { SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa' }
const stamp = 1_800_000_000
let clock = stamp
const now = () => clock * 1000

function request(token) {
  return new Request(origin + '/api/account', {
    headers: { origin, ...(token ? { cookie: `${sessionCookie}=${token}` } : {}) },
  })
}

async function signedIn(store, userId, login) {
  const token = 'sessioncookie-' + userId
  await store.upsertUser({ user_id: userId, github_id: userId, login, name: login })
  await store.createSession({
    session_hash: sha256(token),
    user_id: userId,
    expires_at: stamp + 500_000,
  })
  return token
}

async function noticesOf(store, token, more = {}) {
  const res = await account({ env: { ...env, ...more }, store, now })(request(token))
  assert.equal(res.status, 200)
  const body = await res.json()
  return body.billing_notices
}

test('a past_due payment warns through the grace period and after it ends', async () => {
  clock = stamp
  const store = memoryStore()
  const token = await signedIn(store, 'usr_pay', 'payer')
  const until = stamp - 3600
  await store.saveEntitlement({
    user_id: 'usr_pay', plan: 'pro', status: 'past_due', until_at: until,
    stripe_customer_id: 'cus_test_8f', stripe_subscription_id: 'sub_test_8f',
  })

  let notices = await noticesOf(store, token)
  assert.deepEqual(notices, [
    { kind: 'payment_failed', action: 'payment_method', at: until + 259200 },
  ])
  assert.equal(notices[0].at - stamp, 71 * 3600)
  const text = JSON.stringify(notices)
  assert.equal(text.includes('cus_test_8f'), false)
  assert.equal(text.includes('sub_test_8f'), false)

  // The lease stops after the grace that the site has set, so the page names that moment.
  const day = { SPOOL_PAST_DUE_GRACE_SECONDS: '86400' }
  assert.deepEqual(await noticesOf(store, token, day), [{ kind: 'payment_failed', action: 'payment_method', at: until + 86400 }])
  clock = until + 86400
  assert.deepEqual(await noticesOf(store, token, day), [{ kind: 'payment_grace_ended', action: 'payment_method', at: until + 86400 }])

  clock = until + 259200 + 1
  notices = await noticesOf(store, token)
  assert.deepEqual(notices, [
    { kind: 'payment_grace_ended', action: 'payment_method', at: until + 259200 },
  ])
})

test('an active subscription warns inside three days, quiet beyond it', async () => {
  clock = stamp
  const store = memoryStore()
  const token = await signedIn(store, 'usr_sub', 'subby')
  const row = {
    user_id: 'usr_sub', plan: 'pro', status: 'active',
    stripe_customer_id: 'cus_test_8f', stripe_subscription_id: 'sub_test_8f',
  }

  await store.saveEntitlement({ ...row, until_at: stamp + 24 * 3600 })
  assert.deepEqual(await noticesOf(store, token), [
    { kind: 'period_ending', action: 'manage', at: stamp + 24 * 3600 },
  ])

  await store.saveEntitlement({ ...row, until_at: stamp + 10 * 24 * 3600 })
  assert.deepEqual(await noticesOf(store, token), [])

  await store.saveEntitlement({ ...row, until_at: stamp - 60 })
  assert.deepEqual(await noticesOf(store, token), [
    { kind: 'period_update_pending', action: 'manage', at: null },
  ])
})

test('other entitlement states map to their notices', async () => {
  clock = stamp
  const cases = [
    ['incomplete', { kind: 'payment_incomplete', action: 'manage', at: null }],
    ['unpaid', { kind: 'payment_grace_ended', action: 'payment_method', at: null }],
    ['paused', { kind: 'subscription_paused', action: 'manage', at: null }],
    ['canceled', { kind: 'subscription_ended', action: 'choose_plan', at: null }],
    ['incomplete_expired', { kind: 'subscription_ended', action: 'choose_plan', at: null }],
  ]
  for (const [status, expected] of cases) {
    const store = memoryStore()
    const token = await signedIn(store, 'usr_st', 'stater')
    await store.saveEntitlement({
      user_id: 'usr_st', plan: 'pro', status, until_at: 0,
      stripe_subscription_id: 'sub_test_8f',
    })
    assert.deepEqual(await noticesOf(store, token), [expected])
  }
})

test('no entitlement and another user give an empty list', async () => {
  clock = stamp
  const store = memoryStore()
  const token = await signedIn(store, 'usr_none', 'none')
  assert.deepEqual(await noticesOf(store, token), [])

  const warned = await signedIn(store, 'usr_warned', 'warned')
  await store.saveEntitlement({
    user_id: 'usr_warned', plan: 'pro', status: 'past_due', until_at: stamp - 3600,
    stripe_subscription_id: 'sub_test_8f',
  })
  assert.equal((await noticesOf(store, token)).length, 0)
  assert.equal((await noticesOf(store, warned))[0].kind, 'payment_failed')
})
