import test from 'node:test'
import assert from 'node:assert/strict'
import {handler as device} from './cloud/device.mjs'
import {handler as link} from './cloud/link.mjs'
import {handler as status} from './cloud/status.mjs'
import {handler as heartbeat} from './cloud/heartbeat.mjs'
import {handler as lease} from './cloud/lease.mjs'
import {handler as checkpoint} from './cloud/checkpoint.mjs'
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
