import test from 'node:test'
import assert from 'node:assert/strict'
import {POST as connect} from './api/cloud/connect.mjs'
import {GET as resources} from './api/cloud/resources.mjs'
import {useStore} from './api/cloud/state.mjs'
import {sha256} from './lib/cloud.mjs'
import {memoryStore} from './lib/store.mjs'
import {open} from './api/cloud/grants.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'
process.env.SPOOL_CLOUD_KMS_KEY ??= Buffer.alloc(32, 7).toString('base64')

const cookie = 'sessioncookievaluefortest'
const otherCookie = 'sessioncookievalueforother'
const user = {user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'}
const other = {user_id: 'usr_other', github_id: '2', login: 'hubot', name: 'Hubot'}
const key = Buffer.from(process.env.SPOOL_CLOUD_KMS_KEY, 'base64')

function signed(path, {method = 'GET', body, session = cookie} = {}) {
  return new Request(`https://spoolsf.com${path}`, {
    method,
    headers: {
      cookie: 'spool_session=' + session,
      'content-type': 'application/json',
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

test('connect stores a token and never echoes it', async () => {
  const store = await ready()
  const token = 'tok_secret_value_never_echo'
  const out = await connect(signed('/api/cloud/connect', {
    method: 'POST',
    body: {provider: 'claude', token, name: 'Claude plan', kind: 'plan'},
  }))
  assert.equal(out.status, 200)
  const text = await out.text()
  assert.equal(text.includes(token), false)
  const body = JSON.parse(text)
  assert.equal(body.stored, true)
  assert.equal(body.provider, 'claude')
  assert.equal('token' in body, false)
  const stored = await store.grants(user.user_id)
  assert.equal(stored.length, 1)
  assert.equal(stored[0].ciphertext.includes(token), false)
  assert.equal('token' in stored[0], false)
  const opened = open(key, {
    userId: user.user_id, grantId: stored[0].grant_id, scope: stored[0].scope, ciphertext: stored[0].ciphertext,
  })
  assert.equal(opened.secret, token)
})

test('the resource dashboard JSON has no secret values', async () => {
  await ready()
  const token = 'tok_secret_value_never_echo'
  await connect(signed('/api/cloud/connect', {
    method: 'POST',
    body: {provider: 'codex', token, name: 'Codex plan', kind: 'plan'},
  }))
  const out = await resources(signed('/api/cloud/resources'))
  assert.equal(out.status, 200)
  const text = await out.text()
  assert.equal(text.includes(token), false)
  assert.equal(text.includes('token'), false)
  const body = JSON.parse(text)
  assert.equal(body.resources.length, 1)
  assert.equal(body.resources[0].provider, 'codex')
  assert.equal(body.resources[0].kind, 'plan')
  assert.equal(body.resources[0].remaining, 'unknown')
})

test('connect and resources refuse a signed-out caller', async () => {
  await ready()
  const connectOut = await connect(new Request('https://spoolsf.com/api/cloud/connect', {
    method: 'POST',
    headers: {'content-type': 'application/json'},
    body: JSON.stringify({provider: 'claude', token: 'tok_secret_value_never_echo'}),
  }))
  assert.equal(connectOut.status, 401)
  const fake = await connect(signed('/api/cloud/connect', {
    method: 'POST',
    session: 'sess_test',
    body: {provider: 'claude', token: 'tok_secret_value_never_echo'},
  }))
  assert.equal(fake.status, 401)
  const resourcesOut = await resources(new Request('https://spoolsf.com/api/cloud/resources'))
  assert.equal(resourcesOut.status, 401)
})

test('hosts that are none are refused, and a store that is down is no sign-out', async () => {
  const store = await ready()
  const body = {provider: 'claude', token: 'tok_secret_value_never_echo', hosts: ['not a host']}
  assert.equal((await connect(signed('/api/cloud/connect', {method: 'POST', body}))).status, 400)
  assert.deepEqual(await store.grants(user.user_id), [])
  const {error} = console
  console.error = () => {}
  try {
    store.sessionByHash = async () => { throw new Error('store') }
    assert.equal((await resources(signed('/api/cloud/resources'))).status, 503)
  } finally { console.error = error }
})

test('resources lists only the signed-in user', async () => {
  await ready()
  await connect(signed('/api/cloud/connect', {
    method: 'POST',
    body: {provider: 'claude', token: 'tok_owner_secret_never_echo', name: 'Claude plan', kind: 'plan'},
  }))
  await connect(signed('/api/cloud/connect', {
    method: 'POST',
    session: otherCookie,
    body: {provider: 'codex', token: 'tok_other_secret_never_echo', name: 'Codex plan', kind: 'plan'},
  }))
  const mine = await (await resources(signed('/api/cloud/resources'))).json()
  assert.equal(mine.resources.length, 1)
  assert.equal(mine.resources[0].provider, 'claude')
  const theirs = await (await resources(signed('/api/cloud/resources', {session: otherCookie}))).json()
  assert.equal(theirs.resources.length, 1)
  assert.equal(theirs.resources[0].provider, 'codex')
})

test('a sealed grant survives a module reload on a shared stand-in', async () => {
  const shared = await ready()
  const token = 'tok_secret_value_never_echo'
  const out = await connect(signed('/api/cloud/connect', {
    method: 'POST',
    body: {provider: 'claude', token, name: 'Claude plan', kind: 'plan'},
  }))
  assert.equal(out.status, 200)
  const stamp = Date.now()
  const connectUrl = new URL('./api/cloud/connect.mjs', import.meta.url).href + '?reload=' + stamp
  const resourcesUrl = new URL('./api/cloud/resources.mjs', import.meta.url).href + '?reload=' + stamp
  const stateUrl = new URL('./api/cloud/state.mjs', import.meta.url).href + '?reload=' + stamp
  const state = await import(stateUrl)
  state.useStore(shared)
  const again = await import(resourcesUrl)
  await import(connectUrl)
  const listed = await (await again.GET(signed('/api/cloud/resources'))).json()
  assert.equal(listed.resources.length, 1)
  assert.equal(listed.resources[0].provider, 'claude')
  const rows = await shared.grants(user.user_id)
  assert.equal(rows[0].ciphertext.includes(token), false)
})
