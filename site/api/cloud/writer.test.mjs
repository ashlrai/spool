import test from 'node:test'
import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'
import {POST as writer} from './writer.mjs'

async function signedIn() {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id: 'owner', github_id: 'owner'})
  await store.saveInstallation({user_id: 'owner', token_hash: sha256('device')})
  const linked = await link(new Request('https://example.test/api/cloud/link', {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify({factory_id: 'one', pool_sha256: 'abc'}),
  }))
  assert.equal(linked.status, 200)
  return store
}

function ask(body, token = 'device') {
  return writer(new Request('https://example.test/api/cloud/writer', {
    method: 'POST',
    headers: {authorization: 'Bearer ' + token, 'content-type': 'application/json'},
    body: JSON.stringify(body),
  }))
}

test('a signed-in factory beat reaches the cloud lease', async t => {
  await signedIn()
  t.after(() => useStore(null))
  const seen = []
  const server = createServer((request, response) => {
    const chunks = []
    request.on('data', chunk => chunks.push(chunk))
    request.on('end', () => {
      seen.push({
        url: request.url,
        auth: request.headers.authorization,
        body: JSON.parse(Buffer.concat(chunks).toString()),
      })
      response.writeHead(200, {'content-type': 'application/json'})
      response.end(JSON.stringify({holder: 'laptop', epoch: 1}))
    })
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => server.close())
  const {port} = server.address()
  process.env.SPOOL_LEASE_URL = 'http://127.0.0.1:' + port
  process.env.SPOOL_LEASE_TOKEN = 'lease-secret'
  t.after(() => {
    delete process.env.SPOOL_LEASE_URL
    delete process.env.SPOOL_LEASE_TOKEN
  })
  const reply = await ask({factory_id: 'one', op: 'beat', host: 'laptop'})
  assert.equal(reply.status, 200)
  assert.deepEqual(await reply.json(), {holder: 'laptop', epoch: 1})
  assert.equal(seen.length, 1)
  assert.equal(seen[0].url, '/lease/one')
  assert.equal(seen[0].auth, 'Bearer lease-secret')
  assert.deepEqual(seen[0].body, {op: 'beat', host: 'laptop'})
  assert.equal(JSON.stringify(seen).includes('device'), false)
})

test('a signed-out beat and a factory that is not linked are refused', async t => {
  await signedIn()
  t.after(() => useStore(null))
  const out = await ask({op: 'beat', host: 'laptop'}, 'other')
  assert.equal(out.status, 401)
  const missing = await ask({factory_id: 'other', op: 'beat', host: 'laptop'})
  assert.equal(missing.status, 400)
  assert.deepEqual(await missing.json(), {error: 'unlinked'})
})

test('an account may ask far more often than its computers do, and not without end', async t => {
  await signedIn()
  t.after(() => useStore(null))
  t.mock.timers.enable({apis: ['Date'], now: 60_000_000})
  const beat = {factory_id: 'one', op: 'beat', host: 'laptop'}
  const real = globalThis.fetch
  globalThis.fetch = async () => Response.json({epoch: 1})
  Object.assign(process.env, {SPOOL_LEASE_URL: 'https://lease.test', SPOOL_LEASE_TOKEN: 'lease-secret'})
  t.after(() => {
    globalThis.fetch = real
    delete process.env.SPOOL_LEASE_URL
    delete process.env.SPOOL_LEASE_TOKEN
  })
  for (let n = 0; n < 6000; n++) assert.equal((await ask(beat)).status, 200, String(n))
  const over = await ask(beat)
  assert.deepEqual([over.status, await over.json()], [429, {error: 'slow_down'}])
  t.mock.timers.tick(60_000)
  assert.equal((await ask(beat)).status, 200)
})
