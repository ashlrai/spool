import test from 'node:test'
import assert from 'node:assert/strict'
import {handler as device, POST as devicePost} from './cloud/device.mjs'
import {POST as tokenPost} from './cloud/device/token.mjs'
import {POST as confirmPost} from './cloud/device/confirm.mjs'
import {handler as link, POST as linkPost} from './cloud/link.mjs'
import {handler as status, GET as statusGet} from './cloud/status.mjs'
import {handler as heartbeat, POST as heartbeatPost} from './cloud/heartbeat.mjs'
import {handler as lease, POST as leasePost} from './cloud/lease.mjs'
import {handler as checkpoint, POST as checkpointPost} from './cloud/checkpoint.mjs'
import {GET as grantsGet, POST as grantsPost} from './cloud/grants.mjs'
import {reset} from './cloud/device.mjs'

const origin = 'https://spoolsf.com'
const routes = [
  ['POST', '/api/cloud/device', device],
  ['POST', '/api/cloud/device/token', device],
  ['POST', '/api/cloud/device/confirm', device],
  ['POST', '/api/cloud/link', link],
  ['GET', '/api/cloud/status', status],
  ['POST', '/api/cloud/heartbeat', heartbeat],
  ['POST', '/api/cloud/lease', lease],
  ['POST', '/api/cloud/checkpoint', checkpoint],
]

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
  return {status: out.status, body: await out.json()}
}

test('routes match the cloud contract', async () => {
  reset()
  for (const [method, path, handler] of routes) {
    const out = await handler(req(method, path))
    assert.notEqual(out.status, 404, path)
  }
})

test('each published route exports the method Vercel calls', async () => {
  reset()
  const published = [
    [devicePost, 'POST', '/api/cloud/device'],
    [tokenPost, 'POST', '/api/cloud/device/token'],
    [confirmPost, 'POST', '/api/cloud/device/confirm'],
    [linkPost, 'POST', '/api/cloud/link'],
    [statusGet, 'GET', '/api/cloud/status'],
    [heartbeatPost, 'POST', '/api/cloud/heartbeat'],
    [leasePost, 'POST', '/api/cloud/lease'],
    [checkpointPost, 'POST', '/api/cloud/checkpoint'],
  ]
  for (const [method, verb, path] of published) {
    assert.equal(typeof method, 'function', path)
    const out = await method(req(verb, path))
    assert.notEqual(out.status, 404, path)
    assert.notEqual(out.status, 500, path)
  }
  const grants = await grantsPost(req('POST', '/api/cloud/grants'))
  assert.equal(grants.status, 503)
  assert.equal((await grants.json()).error, 'unavailable')
  assert.equal((await grantsGet(req('GET', '/api/cloud/grants'))).status, 503)
})

test('a stale epoch is refused', async () => {
  reset()
  const started = await call(device, 'POST', '/api/cloud/device')
  await call(device, 'POST', '/api/cloud/device/confirm', {
    body: {user_code: started.body.user_code},
    cookie: 'sess_test',
  })
  const token = await call(device, 'POST', '/api/cloud/device/token', {
    body: {device_code: started.body.device_code},
  })
  await call(link, 'POST', '/api/cloud/link', {
    token: token.body.device_token,
    body: {factory_id: 'fac_1', pool_sha256: 'abc'},
  })
  const first = await call(lease, 'POST', '/api/cloud/lease', {
    token: token.body.device_token,
    body: {factory_id: 'fac_1', epoch: 1},
  })
  assert.equal(first.status, 200)
  const stale = await call(lease, 'POST', '/api/cloud/lease', {
    token: token.body.device_token,
    body: {factory_id: 'fac_1', epoch: 1},
  })
  assert.equal(stale.status, 409)
  assert.equal(stale.body.error, 'stale_epoch')
})

test('checkpoint rejects vault, pairing books and auth', async () => {
  reset()
  const started = await call(device, 'POST', '/api/cloud/device')
  await call(device, 'POST', '/api/cloud/device/confirm', {
    body: {user_code: started.body.user_code},
    cookie: 'sess_test',
  })
  const token = await call(device, 'POST', '/api/cloud/device/token', {
    body: {device_code: started.body.device_code},
  })
  for (const key of ['vault', 'pairing', 'auth']) {
    const out = await call(checkpoint, 'POST', '/api/cloud/checkpoint', {
      token: token.body.device_token,
      body: {factory_id: 'fac_1', [key]: {secret: 'no'}},
    })
    assert.equal(out.status, 400, key)
  }
})
