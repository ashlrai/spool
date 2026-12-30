import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../lib/store.mjs'
import { handler as session } from './session.mjs'

const origin = 'https://spoolsf.com'
const env = {
  SESSION_SECRET: 'session-test-secret-aaaaaaaaaaaaaaaa',
  SPOOL_TEST_STORE: 'memory',
}

function req() {
  return new Request(origin + '/api/auth/session', {
    headers: { origin, 'x-vercel-forwarded-for': '203.0.113.8' },
  })
}

function world(clock) {
  return session({ env, store: memoryStore(), now: () => clock.t })
}

test('Retry-After is the seconds left in the one-minute window', async () => {
  const clock = { t: Date.parse('2026-12-30T12:00:45.200Z') }
  const get = world(clock)
  let last
  for (let i = 0; i < 31; i++) last = await get(req())
  assert.equal(last.status, 429)
  assert.equal(last.headers.get('retry-after'), '15')
  clock.t += Number(last.headers.get('retry-after')) * 1000
  assert.equal((await get(req())).status, 401)
})

test('a refusal at the start of a minute waits the whole 60 seconds', async () => {
  const clock = { t: Date.parse('2026-12-30T12:00:00Z') }
  const get = world(clock)
  let last
  for (let i = 0; i < 31; i++) last = await get(req())
  assert.equal(last.status, 429)
  assert.equal(last.headers.get('retry-after'), '60')
  clock.t += Number(last.headers.get('retry-after')) * 1000
  assert.equal((await get(req())).status, 401)
})
