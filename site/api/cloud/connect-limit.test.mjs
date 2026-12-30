import test from 'node:test'
import assert from 'node:assert/strict'
import {POST as connect} from './connect.mjs'
import {useStore} from './state.mjs'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'
process.env.SPOOL_CLOUD_KMS_KEY ??= Buffer.alloc(32, 7).toString('base64')

const full = {user_id: 'usr_full', github_id: '41', login: 'fullcat', name: 'Full Cat'}
const other = {user_id: 'usr_other', github_id: '42', login: 'otherbot', name: 'Other Bot'}

async function ready(t) {
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  for (const row of [full, other]) {
    await store.upsertUser(row)
    await store.createSession({
      session_hash: sha256('cookie-' + row.user_id),
      user_id: row.user_id,
      expires_at: Math.floor(Date.now() / 1000) + 3600,
    })
  }
  return store
}

const post = (user, body) => connect(new Request('https://spoolsf.com/api/cloud/connect', {
  method: 'POST',
  headers: {cookie: 'spool_session=cookie-' + user.user_id, 'content-type': 'application/json'},
  body: JSON.stringify({provider: 'claude', hosts: ['api.example.com'], ...body}),
}))

test('a user keeps at most 50 connections', async t => {
  const store = await ready(t)
  for (let number = 1; number <= 50; number++) {
    assert.equal((await post(full, {token: 'tok_' + number})).status, 200)
  }
  const over = await post(full, {token: 'tok_51'})
  assert.equal(over.status, 409)
  assert.deepEqual(await over.json(), {error: 'connection_limit', limit: 50})
  assert.equal((await store.grants(full.user_id)).length, 50)
  const again = await post(full, {token: 'tok_1'})
  assert.equal(again.status, 200)
  assert.equal((await again.json()).duplicate, true)
  assert.equal((await post(other, {token: 'tok_51'})).status, 200)
})

test('a name of 80 characters is kept and one that cannot be shown is refused', async t => {
  const store = await ready(t)
  assert.equal((await post(full, {token: 'tok_long', name: '\u{1F9F5}'.repeat(80)})).status, 200)
  for (const name of ['n'.repeat(81), 7, null, 'two\nlines', 'del\u007f']) {
    const reply = await post(full, {token: 'tok_bad', name})
    assert.equal(reply.status, 400, JSON.stringify(name))
    assert.deepEqual(await reply.json(), {error: 'Invalid connect'})
  }
  assert.equal((await store.grants(full.user_id)).length, 1)
  assert.equal((await post(other, {token: 'tok_blank', name: '   '})).status, 200)
  assert.equal((await store.grants(other.user_id))[0].name, 'claude')
})
