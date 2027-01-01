/** What a month may cost on top of the plan, from the click that sets it to the lease that it stops. */
import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { currentSession } from '../../lib/account.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { POST as lease } from '../cloud/lease.mjs'
import { POST as link } from '../cloud/link.mjs'
import { useStore } from '../cloud/state.mjs'
import { handler } from './cap.mjs'
import { handler as usage } from './usage.mjs'

const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'

/** Two people with a factory each. Both have the same plan. */
async function world(t, {at = '2026-12-15T12:00:00Z', plan = 'pro'} = {}) {
  // The lease and the usage report must see the same month as the recorded runs.
  t.mock.timers.enable({apis: ['Date'], now: new Date(at)})
  const period = new Date().toISOString().slice(0, 7)
  const store = useStore(memoryStore())
  const options = { env: { SESSION_SECRET: secret, SPOOL_TEST_STORE: 'memory' }, store, fetcher: () => assert.fail('nobody asks Stripe here') }
  const cap = handler(options), month = usage(options)
  const person = async (name, id) => {
    const cookie = { cookie: `${sessionCookie}=${name}` }
    await store.upsertUser({ user_id: name, github_id: id, login: name })
    await store.createSession({ user_id: name, session_hash: sha256(name), expires_at: Date.now() / 1000 + 600 })
    await store.saveInstallation({ user_id: name, installation_id: 'test', token_hash: sha256('device-' + name) })
    await store.saveEntitlement({ user_id: name, plan, status: 'active' })
    const cloud = (act, body) => act(new Request('https://example.com/api/cloud/x', {
      method: 'POST', headers: { authorization: 'Bearer device-' + name, 'content-type': 'application/json' }, body: JSON.stringify(body),
    }))
    assert.equal((await cloud(link, { factory_id: 'fac_' + name, pool_sha256: 'abc' })).status, 200)
    const { session } = await currentSession(new Request(origin, { headers: cookie }), store, Date.now(), secret)
    let epoch = 0, sequence = 0
    return {
      set: async (cap_usd, headers = {}) => (await cap(new Request(origin + '/api/billing/cap', {
        method: 'POST', headers: { origin, ...cookie, 'x-csrf-token': session.csrf, 'content-type': 'application/json', ...headers }, body: JSON.stringify({ cap_usd }),
      }))).status,
      runs: units => store.recordUsage([{ user_id: name, meter: 'agent_run', period, sequence: sequence++, units }]),
      async starts() {
        const answer = await (await cloud(lease, { factory_id: 'fac_' + name, epoch: ++epoch })).json()
        return answer.error ?? 'yes'
      },
      report: async () => (await (await month(new Request(origin + '/api/billing/usage?spend_cap=1', { headers: cookie }))).json()).spend_cap,
    }
  }
  return { ann: await person('ann', 1), bob: await person('bob', 2) }
}

// Near the end of the month the same run count no longer projects reaching the cap.
const clocks = [
  ['first day', '2026-12-01T12:00:00Z', true],
  ['midmonth', '2026-12-15T12:00:00Z', true],
  ['last minute', '2026-12-31T23:59:00Z', false],
]
for (const [when, at, projected] of clocks) test(`a limit of your own stops your factory there, and nobody else at it (${when})`, async t => {
  const { ann, bob } = await world(t, {at})
  assert.equal(await ann.set(20), 200)
  // Pro has 200 runs. 160 more cost $19.20, and another 7 bring that to $20.04.
  for (const one of [ann, bob]) await one.runs(360)
  assert.deepEqual([await ann.starts(), await bob.starts()], ['yes', 'yes'])
  assert.deepEqual(await ann.report(), { cap_cents: 2000, remaining_cents: 80, state: 'warning', projected_to_reach: projected })
  for (const one of [ann, bob]) await one.runs(7)
  assert.deepEqual([await ann.starts(), await bob.starts()], ['spend_cap_reached', 'yes'])
  assert.equal((await ann.report()).state, 'reached')
  assert.equal((await bob.report()).cap_cents, 10_000)

  // More than the plan has by itself, and then what it has by itself.
  assert.equal(await ann.set(250), 200)
  assert.deepEqual([await ann.starts(), (await ann.report()).cap_cents], ['yes', 25_000])
  assert.equal(await ann.set(null), 200)
  assert.equal((await ann.report()).cap_cents, 10_000)
})

for (const [when, at, projected] of clocks) test(`a limit of nothing leaves all that the plan includes (${when})`, async t => {
  const { ann } = await world(t, {at})
  assert.equal(await ann.set(0), 200)
  await ann.runs(199)
  assert.equal(await ann.starts(), 'yes')
  assert.deepEqual(await ann.report(), { cap_cents: 0, remaining_cents: 0, state: 'ok', projected_to_reach: projected })
  await ann.runs(1)
  // The next run is the first one that costs.
  assert.equal(await ann.starts(), 'spend_cap_reached')
  assert.equal((await ann.report()).state, 'reached')
})

test('only a person on this site can set it, and only to whole dollars', async t => {
  const { ann } = await world(t)
  for (const [headers, status] of [
    [{ cookie: '' }, 401], [{ origin: 'https://example.com' }, 403], [{ 'x-csrf-token': 'guess' }, 403],
    [{ cookie: '', authorization: 'Bearer device-ann' }, 401],
  ]) assert.equal(await ann.set(500, headers), status)
  for (const cap of [-1, 1.5, '20', true, [20], 100_001, undefined]) assert.equal(await ann.set(cap), 400, String(cap))
  assert.equal((await ann.report()).cap_cents, 10_000)
  assert.equal(await ann.set(100_000), 200)
})

test('a contract sets its own limit', async t => {
  const { ann } = await world(t, {plan:'enterprise'})
  assert.equal(await ann.set(20), 409)
  assert.equal((await ann.report()).cap_cents, null)
})
