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
    seen.calls.push(url)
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

const ask = factory_id => writer(new Request('https://example.test/api/cloud/writer', {
  method: 'POST',
  headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
  body: JSON.stringify({factory_id, op: 'beat'}),
}))

const untilAbort = signal => new Promise((resolve, reject) => {
  signal.addEventListener('abort', () => reject(signal.reason))
})

const reply = () => new Response('{"epoch":1}', {status: 200})

async function timedOut(answer, seen) {
  seen.deadline.abort()
  const out = await answer
  assert.equal(out.status, 504)
  assert.deepEqual(await out.json(), {error: 'lease_timeout'})
  assert.deepEqual(seen.deadlines, [8000])
  assert.equal(seen.calls.length, 1)
}

test('a lease service that does not answer ends in 504, asked once', async t => {
  let called
  const waiting = new Promise(resolve => { called = resolve })
  const seen = await ready(t, 'one', signal => {
    called()
    return signal ? untilAbort(signal) : reply()
  })
  const answer = ask('one')
  await waiting
  await timedOut(answer, seen)
})

test('the deadline also covers reading the answer', async t => {
  let reading
  const waiting = new Promise(resolve => { reading = resolve })
  const seen = await ready(t, 'one', signal => ({status: 200, text() {
    reading()
    return signal ? untilAbort(signal) : Promise.resolve('{"epoch":1}')
  }}))
  const answer = ask('one')
  await Promise.race([waiting, answer])
  await timedOut(answer, seen)
})

test('a connection that fails ends in 503, asked once', async t => {
  const seen = await ready(t, 'one', async () => { throw new TypeError('fetch failed') })
  const out = await ask('one')
  assert.equal(out.status, 503)
  assert.deepEqual(await out.json(), {error: 'unavailable'})
  assert.equal(seen.calls.length, 1)
})

test('the factory id cannot change the upstream path', async t => {
  const seen = await ready(t, 'a/b?c', reply)
  assert.equal((await ask('a/b?c')).status, 200)
  assert.deepEqual(seen.calls, ['https://lease.test/lease/a%2Fb%3Fc'])
})
