import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate} from 'node:timers/promises'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as checkpoint} from './checkpoint.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'
import {GET as status} from './status.mjs'

async function call(handler, path, {body, user = 'owner', expected = 200} = {}) {
  const response = await handler(new Request('https://example.test/api/cloud/' + path, {
    method: body ? 'POST' : 'GET',
    headers: {authorization: 'Bearer ' + user, 'content-type': 'application/json'},
    body: JSON.stringify(body),
  }))
  assert.equal(response.status, expected)
  return response.json()
}

async function linked(t) {
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  for (const user_id of ['owner', 'other']) {
    await store.upsertUser({user_id, github_id: user_id})
    await store.saveInstallation({user_id, token_hash: sha256(user_id)})
  }
  await call(link, 'link', {body: {factory_id: 'first', pool_sha256: 'abc'}})
  await store.saveEntitlement({user_id: 'owner', plan: 'pro', status: 'active'})
  return store
}

test('status starts all three reads together and skips reads for unlinked factories', async t => {
  const store = await linked(t)
  const receipts = [{type: 'pull_request', id: 1, merged_at: 0, checks_passed: true}]
  await call(checkpoint, 'checkpoint', {body: {factory_id: 'first', receipts}})

  const gate = Promise.withResolvers()
  const started = []
  const reads = ['checkpointOf', 'entitlement', 'lease']
  for (const name of reads) {
    const read = store[name]
    store[name] = async (...args) => {
      started.push(name)
      await gate.promise
      return read(...args)
    }
  }

  const pending = call(status, 'status?factory_id=first')
  try {
    for (let i = 0; i < 3; i++) await setImmediate()
    assert.deepEqual(started.toSorted(), reads)
  } finally {
    gate.resolve()
  }
  const report = await pending
  assert.deepEqual(report.link, {factory_id: 'first'})
  assert.equal(report.entitlement.plan, 'pro')
  assert.equal(report.outcomes.verified, 1)

  const refused = await call(status, 'status?factory_id=missing', {expected: 400})
  assert.deepEqual(refused, {error: 'unlinked'})
  assert.equal(started.length, 3)

  started.length = 0
  const empty = await call(status, 'status', {user: 'other'})
  assert.equal(empty.link, null)
  assert.deepEqual(started, ['entitlement'])
})

test('a failed status read returns the store error', async t => {
  const store = await linked(t)
  store.checkpointOf = async () => { throw new Error('checkpoint') }
  const failed = await call(status, 'status?factory_id=first', {expected: 503})
  assert.deepEqual(failed, {error: 'unavailable'})
})
