import test from 'node:test'
import assert from 'node:assert/strict'
import { hmac, origin, readJson, readRaw, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from '../billing/portal.mjs'

const portalUrl = 'https://billing.stripe.com/session/test'
const request = (body, headers = {}) => new Request(origin + '/api/billing/portal', {
  method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body, duplex: 'half',
})

async function signedInPortal() {
  const store = memoryStore()
  const env = { SESSION_SECRET: 'test'.repeat(8), STRIPE_SECRET_KEY: 'test', SPOOL_TEST_STORE: 'memory' }
  const token = 'portal-session'
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.createSession({ user_id: 'user', session_hash: sha256(token), expires_at: 3600 })
  await store.saveEntitlement({ user_id: 'user', stripe_customer_id: 'cus_stored' })
  const fetcher = async () => Response.json({ url: portalUrl })
  const portal = handler({ store, env, fetcher, now: () => 0, pricing: { plans: [] } })
  return body => portal(request(body, {
    origin, cookie: sessionCookie + '=' + token, 'x-csrf-token': hmac(env.SESSION_SECRET, 'csrf:' + token),
  }))
}

async function checkCancellation(read, expectedChunks) {
  let chunks = 0, canceled = false
  const body = new ReadableStream({
    pull(controller) {
      const chunk = Buffer.alloc(1024, ' ')
      if (chunks === 0) chunk.write('{}')
      controller.enqueue(chunk)
      if (++chunks === 1000) controller.close()
    },
    cancel() { canceled = true },
  }, { highWaterMark: 0 }) // Count only the chunks the reader asks for.
  assert.equal(await read(body), 413)
  assert.equal(chunks, expectedChunks)
  assert.equal(canceled, true)
}

test('without Content-Length the billing portal cancels on the first chunk over 4096 bytes', async () => {
  const post = await signedInPortal()
  await checkCancellation(async body => (await post(body)).status, 5)
})

test('the billing portal limits UTF-8 bytes even when the JSON has fewer characters', async () => {
  const post = await signedInPortal()
  const body = JSON.stringify({ pad: 'é'.repeat(2495) })
  assert.equal(Buffer.byteLength(body), 5000)
  assert.ok(body.length < 4096)
  assert.equal((await post(body)).status, 413)
})

test('the billing portal accepts a small JSON object', async () => {
  const post = await signedInPortal()
  const response = await post(JSON.stringify({ flow: 'manage' }))
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { url: portalUrl })
})

test('raw bodies stop at the first chunk over 65536 bytes', async () => {
  await checkCancellation(async body => (await readRaw(request(body))).error, 65)
})

test('the declared length is checked before reading and cannot override the byte limit', async () => {
  for (const read of [readJson, readRaw]) {
    const declared = request('{}', { 'content-length': '3' })
    assert.deepEqual(await read(declared, 2), { error: 413 })
    assert.equal(declared.bodyUsed, false)
    assert.deepEqual(await read(request('{} ', { 'content-length': '2' }), 2), { error: 413 })
  }
})

test('at the byte limit both readers decode split UTF-8 and only raw keeps the byte order mark', async () => {
  const bytes = Buffer.from('\uFEFF{"x":"é"}')
  const cut = bytes.indexOf('é') + 1
  function split() {
    return request(new ReadableStream({
      start(controller) {
        controller.enqueue(bytes.subarray(0, cut))
        controller.enqueue(bytes.subarray(cut))
        controller.close()
      },
    }))
  }
  assert.deepEqual(await readRaw(split(), bytes.length), { value: bytes.toString() })
  assert.deepEqual(await readJson(split(), bytes.length), { value: { x: 'é' } })
})

test('empty bodies, invalid JSON and other content types keep their existing results', async () => {
  assert.deepEqual(await readRaw(request()), { value: '' })
  for (const body of [undefined, '', '{', 'null', '[]', '42']) {
    assert.deepEqual(await readJson(request(body)), { error: 400 })
  }
  assert.deepEqual(await readJson(request('{}', { 'content-type': 'text/plain' })), { error: 415 })
})
