import test from 'node:test'
import assert from 'node:assert/strict'
import {createHmac} from 'node:crypto'
import {accept, verify} from './signature.mjs'

const secret = 'whsec_made_up_secret'
const payload = '{"id":"evt_1","type":"ping"}'
const now = 1_700_000_000

function sign(body, key, stamped) {
  const digest = createHmac('sha256', key).update(`${stamped}.${body}`).digest('hex')
  return `t=${stamped},v1=${digest}`
}

test('a correctly signed payload passes', () => {
  assert.equal(verify(payload, sign(payload, secret, now), secret, now), true)
})

test('a changed payload, a changed secret, and an old timestamp each fail', () => {
  const header = sign(payload, secret, now)
  assert.throws(() => verify(payload + ' ', header, secret, now))
  assert.throws(() => verify(payload, header, 'other-secret', now))
  assert.throws(() => verify(payload, sign(payload, secret, now - 301), secret, now))
})

test('the same event id is new once and replay afterwards', () => {
  const store = new Map()
  assert.equal(accept('evt_1', store), 'new')
  assert.equal(accept('evt_1', store), 'replay')
  assert.equal(accept('evt_2', store), 'new')
})

test('no error text contains the secret', () => {
  const header = sign(payload, secret, now)
  for (const run of [
    () => verify(payload, '', secret, now),
    () => verify(payload + 'x', header, secret, now),
    () => verify(payload, header, 'wrong-' + secret, now),
  ]) {
    try {
      run()
      assert.fail('expected a refusal')
    } catch (err) {
      const text = String(err && err.message ? err.message : err)
      assert.equal(text.includes(secret), false, text)
      assert.equal(text.includes(payload), false, text)
      assert.equal(text.includes(header), false, text)
    }
  }
})
