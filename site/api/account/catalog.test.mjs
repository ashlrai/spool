import test from 'node:test'
import assert from 'node:assert/strict'
import { handler as account } from '../account.mjs'
import { sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'

const origin = 'https://spoolsf.com'
const prices = {
  STRIPE_PRICE_PRO_MONTHLY: 'price_test_pro_monthly_8f',
  STRIPE_PRICE_PRO_ANNUAL: 'price_test_pro_annual_8f',
  STRIPE_PRICE_TEAM_MONTHLY: 'price_test_team_monthly_8f',
  STRIPE_PRICE_TEAM_ANNUAL: 'price_test_team_annual_8f',
}
const env = { SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa', SPOOL_CLOUD_CHECKOUT: 'open', ...prices }

function request(token) {
  return new Request(origin + '/api/account', {
    headers: { origin, ...(token ? { cookie: `${sessionCookie}=${token}` } : {}) },
  })
}

async function signedIn() {
  const store = memoryStore()
  const token = 'sessioncookievaluefortest'
  await store.upsertUser({ user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat' })
  await store.createSession({
    session_hash: sha256(token),
    user_id: 'usr_test',
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  return { store, token }
}

test('GET /api/account answers the catalog fields of the real pricing file', async () => {
  const { store, token } = await signedIn()
  const res = await account({ env, store })(request(token))
  assert.equal(res.status, 200)
  const body = await res.json()
  const byId = Object.fromEntries(body.plans.map(plan => [plan.id, plan]))

  const pro = byId.pro
  assert.equal(pro.monthly, '$29 a month')
  assert.equal(pro.annual, '$290 a year')
  assert.equal(pro.included.agent_runs, 200)
  assert.equal(pro.included.hosted_factory_hours, 730)
  assert.equal(pro.included.linked_repos, 5)
  assert.equal(pro.hosted_factory, true)
  assert.equal(pro.failover, true)
  assert.deepEqual(pro.checkout_available, { month: true, year: true })

  assert.equal(byId.local.monthly, '$0')
  assert.equal(byId.local.annual, '$0')
  assert.deepEqual(byId.local.checkout_available, { month: false, year: false })
  assert.equal(byId.payg.monthly, '$0 plus meters')
  assert.equal(byId.payg.annual, '$0 plus meters')
  assert.equal(byId.team.monthly, '$39 a seat a month')
  assert.equal(byId.team.annual, '$390 a seat a year')
  assert.equal(byId.team.per_seat, true)
  assert.equal(byId.team.min_seats, 2)
  assert.equal(byId.enterprise.monthly, 'contact')
  assert.equal(byId.enterprise.annual, 'contact')
  assert.equal(byId.enterprise.checkout_available.month, false)

  assert.equal(body.byo_compute_billed, false)

  // The earlier fields stay, and no Stripe price id leaks into the new ones.
  assert.equal(pro.paid, true)
  assert.equal(pro.name, 'Pro')
  const added = plan => ({
    monthly: plan.monthly, annual: plan.annual, per_seat: plan.per_seat, min_seats: plan.min_seats,
    hosted_factory: plan.hosted_factory, included: plan.included, failover: plan.failover,
    checkout_available: plan.checkout_available, byo_compute_billed: plan.byo_compute_billed,
  })
  for (const plan of body.plans) {
    const text = JSON.stringify(added(plan))
    for (const id of Object.values(prices)) assert.equal(text.includes(id), false, id)
    assert.equal('stripePriceId' in plan, false)
    assert.equal('prices' in plan, false)
  }
})

test('a signed-out request still returns 401', async () => {
  const { store } = await signedIn()
  const res = await account({ env, store })(request())
  assert.equal(res.status, 401)
})

test('injected pricing uses the normalized injected plans only', async () => {
  const { store, token } = await signedIn()
  const pricing = {
    defaultPlan: 'free',
    plans: [
      { id: 'free', name: 'Free', quotas: { factories: 1 } },
      { id: 'cloud', name: 'Cloud', price: { amount: 20, currency: 'usd', interval: 'month' }, stripePriceId: 'price_test_cloud_8f', quotas: { factories: 3 } },
    ],
  }
  const res = await account({ env, store, pricing })(request(token))
  assert.equal(res.status, 200)
  const body = await res.json()
  assert.equal(body.plans.length, 2)
  const cloud = body.plans.find(plan => plan.id === 'cloud')
  assert.equal(cloud.monthly, '$20 a month')
  assert.equal(cloud.included.linked_repos, 3)
  assert.deepEqual(cloud.checkout_available, { month: true, year: false })
  const text = JSON.stringify(body.plans)
  assert.equal(text.includes('price_test_cloud_8f'), false)
})
