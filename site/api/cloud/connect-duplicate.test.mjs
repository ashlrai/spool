import test from 'node:test'
import assert from 'node:assert/strict'
import {POST as connect} from './connect.mjs'
import {useStore} from './state.mjs'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'
process.env.SPOOL_CLOUD_KMS_KEY ??= Buffer.alloc(32, 7).toString('base64')

const cookie = 'sessioncookievaluefordup'
const otherCookie = 'sessioncookievaluefordupother'
const user = {user_id: 'usr_dup', github_id: '31', login: 'dupcat', name: 'Dup Cat'}
const other = {user_id: 'usr_dupother', github_id: '32', login: 'dupbot', name: 'Dup Bot'}

function signed(path, {method = 'GET', body, session = cookie, headers = {}} = {}) {
  return new Request(`https://spoolsf.com${path}`, {
    method,
    headers: {
      cookie: 'spool_session=' + session,
      'content-type': 'application/json',
      ...headers,
    },
    ...(body ? {body: JSON.stringify(body)} : {}),
  })
}

async function signIn(store, row, session) {
  await store.upsertUser(row)
  await store.createSession({
    session_hash: sha256(session),
    user_id: row.user_id,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
}

async function ready() {
  const store = useStore(memoryStore())
  await signIn(store, user, cookie)
  await signIn(store, other, otherCookie)
  return store
}

const post = (body, options = {}) => connect(signed('/api/cloud/connect', {method: 'POST', body, ...options}))

test('connecting the same credential twice returns the first grant', async () => {
  const store = await ready()
  const token = 'tok_duplicate_never_echo'
  const body = {provider: 'claude', token, hosts: ['api.example.com'], kind: 'plan'}
  const first = await (await post(body)).json()
  assert.equal(first.stored, true)
  const second = await post(body)
  assert.equal(second.status, 200)
  const text = await second.text()
  assert.equal(text.includes(token), false)
  const again = JSON.parse(text)
  assert.equal(again.id, first.id)
  assert.equal(again.provider, 'claude')
  assert.equal(again.stored, true)
  assert.equal(again.duplicate, true)
  const stored = await store.grants(user.user_id)
  assert.equal(stored.length, 1)
  assert.equal(stored[0].grant_id, first.id)
})

test('normalized hosts still match a stored grant', async () => {
  const store = await ready()
  const token = 'tok_normalized_never_echo'
  const first = await (await post({provider: 'claude', token, hosts: ['one.example.com', 'two.example.com']})).json()
  const again = await (await post({provider: 'claude', token, hosts: ['TWO.example.com', 'one.example.com', 'two.example.com']})).json()
  assert.equal(again.id, first.id)
  assert.equal(again.duplicate, true)
  assert.equal((await store.grants(user.user_id)).length, 1)
})

test('a changed host list stores a second grant', async () => {
  const store = await ready()
  const token = 'tok_hosts_changed_never_echo'
  const first = await (await post({provider: 'claude', token, hosts: ['one.example.com']})).json()
  const second = await (await post({provider: 'claude', token, hosts: ['other.example.com']})).json()
  assert.equal(second.stored, true)
  assert.equal('duplicate' in second, false)
  assert.notEqual(second.id, first.id)
  assert.equal((await store.grants(user.user_id)).length, 2)
})

test('a changed token stores a second grant', async () => {
  const store = await ready()
  const first = await (await post({provider: 'claude', token: 'tok_first_never_echo', hosts: ['api.example.com']})).json()
  const second = await (await post({provider: 'claude', token: 'tok_second_never_echo', hosts: ['api.example.com']})).json()
  assert.equal('duplicate' in second, false)
  assert.notEqual(second.id, first.id)
  assert.equal((await store.grants(user.user_id)).length, 2)
})

test('the same credential for another user is a separate grant', async () => {
  const store = await ready()
  const body = {provider: 'claude', token: 'tok_shared_never_echo', hosts: ['api.example.com']}
  const mine = await (await post(body)).json()
  const theirs = await (await post(body, {session: otherCookie})).json()
  assert.equal(theirs.stored, true)
  assert.equal('duplicate' in theirs, false)
  assert.notEqual(theirs.id, mine.id)
  assert.equal((await store.grants(user.user_id)).length, 1)
  assert.equal((await store.grants(other.user_id)).length, 1)
})

test('an unreadable stored grant does not stop a new connect', async () => {
  const store = await ready()
  await store.saveGrant({user_id: user.user_id, grant_id: 'gr_broken', ciphertext: 'not-a-sealed-grant', scope: 'plan.claude'})
  const out = await post({provider: 'claude', token: 'tok_after_broken_never_echo', hosts: ['api.example.com']})
  assert.equal(out.status, 200)
  const body = await out.json()
  assert.equal(body.stored, true)
  assert.equal('duplicate' in body, false)
  assert.notEqual(body.id, 'gr_broken')
  assert.equal((await store.grants(user.user_id)).length, 2)
})

test('a cross-origin connect is refused before anything is stored', async () => {
  const store = await ready()
  const out = await post(
    {provider: 'claude', token: 'tok_origin_never_echo', hosts: ['api.example.com']},
    {headers: {origin: 'https://evil.example'}},
  )
  assert.equal(out.status, 403)
  assert.deepEqual(await store.grants(user.user_id), [])
  const same = await post(
    {provider: 'claude', token: 'tok_origin_never_echo', hosts: ['api.example.com']},
    {headers: {origin: 'https://spoolsf.com'}},
  )
  assert.equal(same.status, 200)
  assert.equal((await store.grants(user.user_id)).length, 1)
})
