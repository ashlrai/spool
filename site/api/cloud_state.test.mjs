import test from 'node:test'
import assert from 'node:assert/strict'
import {handler as device, forget, reset, standIn, useStore} from './cloud/device.mjs'
import {POST as tokenPost} from './cloud/device/token.mjs'
import {POST as confirmPost} from './cloud/device/confirm.mjs'
import {handler as link} from './cloud/link.mjs'
import {handler as status} from './cloud/status.mjs'
import {handler as heartbeat} from './cloud/heartbeat.mjs'
import {handler as lease} from './cloud/lease.mjs'
import {handler as checkpoint} from './cloud/checkpoint.mjs'
import {accountStore} from './cloud/device.mjs'
import {sha256} from '../lib/cloud.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'

const origin = 'https://spoolsf.com'

function req(method, path, {body, token, cookie} = {}) {
  const headers = {origin, 'content-type': 'application/json'}
  if (token) headers.authorization = 'Bearer ' + token
  if (cookie) headers.cookie = 'spool_session=' + cookie
  return new Request(origin + path, {
    method,
    headers,
    ...(method === 'GET' ? {} : {body: JSON.stringify(body ?? {})}),
  })
}

async function call(handler, method, path, options) {
  const out = await handler(req(method, path, options))
  const text = await out.text()
  return {status: out.status, text, body: text ? JSON.parse(text) : {}}
}

async function signIn(user) {
  const store = accountStore()
  await store.ready()
  await store.upsertUser(user)
  const cookie = 'sessioncookievaluefor' + user.user_id
  await store.createSession({
    session_hash: sha256(cookie),
    user_id: user.user_id,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  const started = await call(device, 'POST', '/api/cloud/device')
  await call(confirmPost, 'POST', '/api/cloud/device/confirm', {
    body: {user_code: started.body.user_code},
    cookie,
  })
  const token = await call(tokenPost, 'POST', '/api/cloud/device/token', {
    body: {device_code: started.body.device_code},
  })
  return token.body.device_token
}

async function ready() {
  reset()
  const shared = standIn()
  useStore(shared)
  const owner = await signIn({user_id: 'usr_owner', github_id: '1', login: 'octocat', name: 'The Octocat'})
  const other = await signIn({user_id: 'usr_other', github_id: '2', login: 'hubot', name: 'Hubot'})
  return {shared, owner, other}
}

test('a heartbeat written then read survives a process cache reset', async () => {
  const {shared, owner} = await ready()
  await call(link, 'POST', '/api/cloud/link', {
    token: owner,
    body: {factory_id: 'fac_1', pool_sha256: 'abc'},
  })
  const beat = await call(heartbeat, 'POST', '/api/cloud/heartbeat', {
    token: owner,
    body: {factory_id: 'fac_1'},
  })
  assert.equal(beat.status, 200)
  forget()
  const seen = await shared.beatOf('usr_owner', 'fac_1')
  assert.equal(typeof seen, 'number')
  const report = await call(status, 'GET', '/api/cloud/status', {token: owner})
  assert.equal(report.body.link.factory_id, 'fac_1')
})

test('link, lease and checkpoint written by one request are visible to the next', async () => {
  const {shared, owner} = await ready()
  await call(link, 'POST', '/api/cloud/link', {
    token: owner,
    body: {factory_id: 'fac_1', pool_sha256: 'abc'},
  })
  const claimed = await call(lease, 'POST', '/api/cloud/lease', {
    token: owner,
    body: {factory_id: 'fac_1', epoch: 1},
  })
  assert.equal(claimed.status, 200)
  const stored = await call(checkpoint, 'POST', '/api/cloud/checkpoint', {
    token: owner,
    body: {factory_id: 'fac_1', jobs: []},
  })
  assert.equal(stored.status, 200)
  forget()
  const report = await call(status, 'GET', '/api/cloud/status', {token: owner})
  assert.equal(report.body.link.factory_id, 'fac_1')
  assert.equal(report.body.lease.epoch, 1)
  const kept = await shared.checkpointOf('usr_owner', 'fac_1')
  assert.equal(JSON.parse(kept.body).factory_id, 'fac_1')
  const read = await call(checkpoint, 'GET', '/api/cloud/checkpoint?factory_id=fac_1', {token: owner})
  assert.equal(read.status, 200)
  assert.equal(read.body.factory_id, 'fac_1')
  assert.equal(read.text.includes('vault'), false)
})

test('another user cannot read or write the factory', async () => {
  const {owner, other} = await ready()
  await call(link, 'POST', '/api/cloud/link', {
    token: owner,
    body: {factory_id: 'fac_1', pool_sha256: 'abc'},
  })
  const report = await call(status, 'GET', '/api/cloud/status', {token: other})
  assert.equal(report.body.link, null)
  const beat = await call(heartbeat, 'POST', '/api/cloud/heartbeat', {
    token: other,
    body: {factory_id: 'fac_1'},
  })
  assert.equal(beat.status, 400)
  const claimed = await call(lease, 'POST', '/api/cloud/lease', {
    token: other,
    body: {factory_id: 'fac_1', epoch: 1},
  })
  assert.equal(claimed.status, 400)
  const stored = await call(checkpoint, 'POST', '/api/cloud/checkpoint', {
    token: other,
    body: {factory_id: 'fac_1', jobs: []},
  })
  assert.equal(stored.status, 400)
  const read = await call(checkpoint, 'GET', '/api/cloud/checkpoint?factory_id=fac_1', {token: other})
  assert.equal(read.status, 400)
})

test('a stale epoch is refused', async () => {
  const {owner} = await ready()
  await call(link, 'POST', '/api/cloud/link', {
    token: owner,
    body: {factory_id: 'fac_1', pool_sha256: 'abc'},
  })
  const first = await call(lease, 'POST', '/api/cloud/lease', {
    token: owner,
    body: {factory_id: 'fac_1', epoch: 1},
  })
  assert.equal(first.status, 200)
  forget()
  const stale = await call(lease, 'POST', '/api/cloud/lease', {
    token: owner,
    body: {factory_id: 'fac_1', epoch: 1},
  })
  assert.equal(stale.status, 409)
  assert.equal(stale.body.error, 'stale_epoch')
})

test('a checkpoint that names vault, pairing, auth, config, push or chat is refused', async () => {
  const {owner} = await ready()
  await call(link, 'POST', '/api/cloud/link', {
    token: owner,
    body: {factory_id: 'fac_1', pool_sha256: 'abc'},
  })
  for (const key of ['vault', 'pairing', 'auth', 'config', 'push', 'chat']) {
    const out = await call(checkpoint, 'POST', '/api/cloud/checkpoint', {
      token: owner,
      body: {factory_id: 'fac_1', [key]: {secret: 'no'}},
    })
    assert.equal(out.status, 400, key)
  }
})
