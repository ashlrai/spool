import test from 'node:test'
import assert from 'node:assert/strict'
import { setImmediate as turn } from 'node:timers/promises'
import { sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './quota.mjs'

const origin = 'https://spoolsf.com'
const env = { SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa' }
const pricing = {
  defaultPlan: 'free',
  plans: [
    { id: 'free', name: 'Free', quotas: { factories: 1 } },
    { id: 'cloud', name: 'Cloud', quotas: { factories: 3, pools: 2 } },
  ],
}

async function signedIn() {
  const store = memoryStore()
  const token = 'sessioncookievaluefortest'
  await store.upsertUser({ user_id: 'usr_test', github_id: '1', login: 'octocat' })
  await store.createSession({
    session_hash: sha256(token), user_id: 'usr_test', expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  const calls = []
  const usage = store.usage.bind(store)
  store.usage = (id, name) => {
    calls.push(name)
    return usage(id, name)
  }
  const get = async name => {
    const response = await handler({ env, store, pricing })(new Request(origin + '/api/account/quota?name=' + name, {
      headers: { origin, cookie: `${sessionCookie}=${token}` },
    }))
    return [response.status, await response.json()]
  }
  return { store, calls, get }
}

test('usage is read while the entitlement is still on its way', async () => {
  const { store, calls, get } = await signedIn()
  let release
  const gate = new Promise(resolve => { release = resolve })
  const read = store.entitlement.bind(store)
  store.entitlement = async id => {
    await gate
    return read(id)
  }
  const answer = get('factories')
  for (let n = 0; n < 20 && !calls.length; n++) await turn()
  assert.deepEqual(calls, ['factories'])
  release()
  assert.deepEqual(await answer, [200, { ok: true, reason: null, limit: 1, used: 0 }])
})

test('a quota that no plan has reads no usage', async () => {
  const { calls, get } = await signedIn()
  assert.deepEqual(await get('nothing'), [403, { ok: false, reason: 'unknown' }])
  assert.deepEqual(calls, [])
})

test('a usage error counts only where the plan has the quota', async () => {
  const { store, get } = await signedIn()
  store.usage = async () => { throw new Error('down') }
  assert.deepEqual(await get('pools'), [403, { ok: false, reason: 'unknown' }])
  assert.equal((await get('factories'))[0], 503)
  await store.saveEntitlement({ user_id: 'usr_test', plan: 'cloud', status: 'canceled' })
  assert.equal((await get('pools'))[0], 503)
})

test('an inactive plan still comes before a full quota', async () => {
  const { store, get } = await signedIn()
  await store.saveEntitlement({ user_id: 'usr_test', plan: 'free', status: 'canceled' })
  await store.addFactory({ user_id: 'usr_test', factory_id: 'one', pool_sha256: 'abc' })
  assert.deepEqual(await get('factories'), [403, { ok: false, reason: 'inactive', limit: 1, used: 1 }])
})
