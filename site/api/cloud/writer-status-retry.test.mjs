import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {useStore} from './state.mjs'
import {POST as writer} from './writer.mjs'

/** A linked factory, a deadline that the test ends itself, and an upstream of its own. */
async function ready(t, factory_id, upstream) {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id: 'owner', github_id: 'owner'})
  await store.saveInstallation({user_id: 'owner', token_hash: sha256('device')})
  await store.addFactory({user_id: 'owner', factory_id, pool_sha256: 'abc'})
  const saved = {fetch: globalThis.fetch, timeout: AbortSignal.timeout}
  const env = {url: process.env.SPOOL_LEASE_URL, token: process.env.SPOOL_LEASE_TOKEN}
  const seen = {deadlines: [], calls: [], deadline: new AbortController()}
  AbortSignal.timeout = ms => {
    seen.deadlines.push(ms)
    return seen.deadline.signal
  }
  globalThis.fetch = async (url, init) => {
    seen.calls.push([url, init])
    return upstream(init.signal, seen)
  }
  process.env.SPOOL_LEASE_URL = 'https://lease.test'
  process.env.SPOOL_LEASE_TOKEN = 'lease-secret'
  t.after(() => {
    useStore(null)
    globalThis.fetch = saved.fetch
    AbortSignal.timeout = saved.timeout
    for (const [name, value] of [['SPOOL_LEASE_URL', env.url], ['SPOOL_LEASE_TOKEN', env.token]]) {
      if (value === undefined) delete process.env[name]
      else process.env[name] = value
    }
  })
  return seen
}

const ask = (factory_id, op) => writer(new Request('https://example.test/api/cloud/writer', {
  method: 'POST',
  headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
  body: JSON.stringify({factory_id, op}),
}))

const dropped = () => { throw new TypeError('fetch failed') }

test('a dropped status read is asked once more on the same deadline', async t => {
  const seen = await ready(t, 'one', (signal, calls) =>
    calls.calls.length === 1 ? dropped() : new Response('{"epoch":1}', {status: 200}))
  const out = await ask('one', 'status')
  assert.equal(out.status, 200)
  assert.deepEqual(await out.json(), {epoch: 1})
  assert.deepEqual(seen.deadlines, [8000])
  assert.equal(seen.calls.length, 2)
  assert.deepEqual(seen.calls[0], seen.calls[1])
  assert.equal(seen.calls[0][0], 'https://lease.test/lease/one')
  assert.equal(seen.calls[0][1].body, JSON.stringify({op: 'status'}))
  assert.equal(seen.calls[0][1].signal, seen.deadline.signal)
})

test('a status read dropped twice ends in 503 after two calls', async t => {
  const seen = await ready(t, 'one', dropped)
  const out = await ask('one', 'status')
  assert.equal(out.status, 503)
  assert.deepEqual(await out.json(), {error: 'unavailable'})
  assert.equal(seen.calls.length, 2)
})

test('a dropped beat is never asked again', async t => {
  const seen = await ready(t, 'one', dropped)
  const out = await ask('one', 'beat')
  assert.equal(out.status, 503)
  assert.deepEqual(await out.json(), {error: 'unavailable'})
  assert.equal(seen.calls.length, 1)
})

test('a status read the lease answered is never asked again', async t => {
  const seen = await ready(t, 'one', () => new Response('{"error":"busy"}', {status: 503}))
  const out = await ask('one', 'status')
  assert.equal(out.status, 503)
  assert.deepEqual(await out.json(), {error: 'busy'})
  assert.equal(seen.calls.length, 1)
})
