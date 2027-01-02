import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../../lib/store.mjs'
import { handler as deviceStart } from './start.mjs'
import { handler as devicePoll } from './poll.mjs'

const origin = 'https://spoolsf.com'
const env = { SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa', SPOOL_TEST_STORE: 'memory' }

function req(path, body) {
  return new Request(origin + path, {
    method: 'POST',
    headers: { origin, 'content-type': 'application/json', 'x-vercel-forwarded-for': '203.0.113.8' },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  })
}

test('a pending device answers one poll per five-second window', async () => {
  let now = Date.parse('2026-12-30T12:00:00Z')
  const store = memoryStore()
  const options = { env, store, now: () => now }
  const start = deviceStart(options), poll = devicePoll(options)
  const started = await start(req('/api/auth/device/start'))
  assert.equal(started.status, 200)
  const { device_code, user_code } = await started.json()

  const first = await poll(req('/api/auth/device/poll', { device_code }))
  assert.equal((await first.json()).error, 'authorization_pending')
  const second = await poll(req('/api/auth/device/poll', { device_code }))
  assert.equal(second.status, 429)
  assert.deepEqual(await second.json(), { error: 'slow_down', interval: 5 })
  assert.equal(second.headers.get('retry-after'), '5')

  now += 5000
  const third = await poll(req('/api/auth/device/poll', { device_code }))
  assert.equal((await third.json()).error, 'authorization_pending')

  await store.approveDevice((await store.deviceByUserCode(user_code, now)).device_hash, 'usr_test')
  const claimed = await poll(req('/api/auth/device/poll', { device_code }))
  assert.equal((await claimed.json()).token_type, 'Bearer')
  const again = await poll(req('/api/auth/device/poll', { device_code }))
  assert.equal((await again.json()).error, 'expired_token')
})
