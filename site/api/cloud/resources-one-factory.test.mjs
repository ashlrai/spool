import test from 'node:test'
import assert from 'node:assert/strict'
import {GET as resources} from './resources.mjs'
import {useStore} from './state.mjs'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'

const cookie = 'sessioncookievaluefortest'
const user = {user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'}
const other = {user_id: 'usr_other', github_id: '2', login: 'monalisa', name: 'Mona Lisa'}

function signed(path) {
  return new Request(`https://spoolsf.com${path}`, {headers: {cookie: 'spool_session=' + cookie}})
}

/** Factories a and b belong to the signed-in user, c to somebody else; reads counts each checkpoint lookup. */
async function ready() {
  const store = useStore(memoryStore())
  await store.upsertUser(user)
  await store.upsertUser(other)
  await store.createSession({
    session_hash: sha256(cookie),
    user_id: user.user_id,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  await store.saveEntitlement({user_id: user.user_id, plan: 'pro', status: 'active'})
  await store.addFactory({user_id: user.user_id, factory_id: 'fac_a', pool_sha256: 'a'})
  await store.addFactory({user_id: user.user_id, factory_id: 'fac_b', pool_sha256: 'b'})
  await store.addFactory({user_id: other.user_id, factory_id: 'fac_c', pool_sha256: 'c'})
  const reads = []
  const checkpointOf = store.checkpointOf.bind(store)
  store.checkpointOf = async (userId, factoryId) => {
    reads.push(factoryId)
    return checkpointOf(userId, factoryId)
  }
  return reads
}

test('?factory_id= returns only that factory and reads only its checkpoint', async () => {
  const reads = await ready()
  const response = await resources(signed('/api/cloud/resources?factory_id=fac_b'))
  assert.equal(response.status, 200)
  const body = await response.json()
  assert.deepEqual(body.factories.map(row => row.factory_id), ['fac_b'])
  assert.deepEqual(reads, ['fac_b'])
  assert.ok(Array.isArray(body.resources))
})

test('readiness and choose still work with factory_id', async () => {
  const reads = await ready()
  const response = await resources(signed('/api/cloud/resources?factory_id=fac_b&readiness=1&choose=1'))
  assert.equal(response.status, 200)
  const body = await response.json()
  assert.deepEqual(body.factories.map(row => row.factory_id), ['fac_b'])
  assert.ok(body.choice)
  assert.deepEqual(reads, ['fac_b'])
})

test('a factory another user linked, or one nobody linked, is unlinked', async () => {
  const reads = await ready()
  for (const path of ['/api/cloud/resources?factory_id=fac_c', '/api/cloud/resources?factory_id=fac_none']) {
    const response = await resources(signed(path))
    assert.equal(response.status, 404, path)
    assert.deepEqual(await response.json(), {error: 'unlinked'})
  }
  assert.deepEqual(reads, [])
})

test('an empty or repeated factory_id is invalid', async () => {
  const reads = await ready()
  for (const path of [
    '/api/cloud/resources?factory_id=',
    '/api/cloud/resources?factory_id',
    '/api/cloud/resources?factory_id=fac_a&factory_id=fac_b',
  ]) {
    const response = await resources(signed(path))
    assert.equal(response.status, 400, path)
    assert.deepEqual(await response.json(), {error: 'invalid_factory'})
  }
  assert.deepEqual(reads, [])
})

test('without factory_id every linked factory is returned and read', async () => {
  const reads = await ready()
  const response = await resources(signed('/api/cloud/resources'))
  assert.equal(response.status, 200)
  const body = await response.json()
  assert.deepEqual(body.factories.map(row => row.factory_id).sort(), ['fac_a', 'fac_b'])
  assert.deepEqual([...reads].sort(), ['fac_a', 'fac_b'])
})
