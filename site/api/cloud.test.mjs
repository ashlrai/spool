import test from 'node:test'
import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {readFileSync} from 'node:fs'
import {handler as device, POST as devicePost} from './cloud/device.mjs'
import {POST as tokenPost} from './cloud/device/token.mjs'
import {POST as confirmPost} from './cloud/device/confirm.mjs'
import {handler as link, POST as linkPost} from './cloud/link.mjs'
import {handler as status, GET as statusGet} from './cloud/status.mjs'
import {handler as heartbeat, POST as heartbeatPost} from './cloud/heartbeat.mjs'
import {handler as lease, POST as leasePost} from './cloud/lease.mjs'
import {handler as checkpoint, POST as checkpointPost, GET as checkpointGet} from './cloud/checkpoint.mjs'
import {GET as grantsGet, POST as grantsPost} from './cloud/grants.mjs'
import {accountStore, hash, memory, reset} from './cloud/device.mjs'
import {sha256} from '../lib/cloud.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'

const origin = 'https://spoolsf.com'
const cookie = 'sessioncookievaluefortest'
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
const leaks = ['vault', 'SESSION_SECRET', process.env.SESSION_SECRET, 'provider_token', 'gho_', 'sess_test']

function req(method, path, {body, token, cookie: session} = {}) {
  const headers = {origin, 'content-type': 'application/json'}
  if (token) headers.authorization = 'Bearer ' + token
  if (session) headers.cookie = 'spool_session=' + session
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

async function signedIn() {
  reset()
  const store = accountStore()
  await store.ready()
  await store.upsertUser({user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'})
  await store.createSession({
    session_hash: sha256(cookie),
    user_id: 'usr_test',
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
}

function noSecrets(text) {
  for (const leak of leaks) assert.equal(text.includes(leak), false, leak)
}

async function login() {
  const started = await call(device, 'POST', '/api/cloud/device')
  noSecrets(started.text)
  const confirmed = await call(confirmPost, 'POST', '/api/cloud/device/confirm', {
    body: {user_code: started.body.user_code},
    cookie,
  })
  noSecrets(confirmed.text)
  const token = await call(tokenPost, 'POST', '/api/cloud/device/token', {
    body: {device_code: started.body.device_code},
  })
  return {started, confirmed, token}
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
    [checkpointGet, 'GET', '/api/cloud/checkpoint'],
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

test('a signed-out confirm is refused', async () => {
  await signedIn()
  const started = await call(device, 'POST', '/api/cloud/device')
  const signedOut = await call(confirmPost, 'POST', '/api/cloud/device/confirm', {
    body: {user_code: started.body.user_code},
  })
  assert.equal(signedOut.status, 401)
  assert.equal(signedOut.body.error, 'signed_out')
  noSecrets(signedOut.text)
  const fake = await call(confirmPost, 'POST', '/api/cloud/device/confirm', {
    body: {user_code: started.body.user_code},
    cookie: 'sess_test',
  })
  assert.equal(fake.status, 401)
  assert.equal(fake.body.error, 'signed_out')
})

test('confirm binds a real session and the token is stored hashed', async () => {
  await signedIn()
  const {started, confirmed, token} = await login()
  assert.equal(started.body.verification_uri, 'https://spoolsf.com/cloud/device')
  assert.equal(confirmed.status, 200)
  assert.equal(token.status, 200)
  assert.equal(typeof token.body.device_token, 'string')
  noSecrets(token.text)
  const issued = token.body.device_token
  assert.equal(memory().tokens.has(hash(issued)), true)
  assert.equal(memory().tokens.has(issued), false)
  for (const row of memory().logins.values()) {
    assert.equal(row.token, undefined)
    assert.equal(row.token_hash, hash(issued))
  }
  const again = await call(tokenPost, 'POST', '/api/cloud/device/token', {
    body: {device_code: started.body.device_code},
  })
  assert.equal(again.body.device_token, undefined)
  assert.equal(again.text.includes(issued), false)
  noSecrets(again.text)
})

test('a local stand-in speaks the hosted device paths end to end', async () => {
  await signedIn()
  const server = createServer(async (request, response) => {
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    const path = new URL(request.url, origin).pathname
    const handler = path === '/api/cloud/status' ? status
      : path === '/api/cloud/link' ? link
      : device
    const headers = {origin, 'content-type': request.headers['content-type'] ?? 'application/json'}
    if (request.headers.cookie) headers.cookie = request.headers.cookie
    if (request.headers.authorization) headers.authorization = request.headers.authorization
    const out = await handler(new Request(origin + path, {
      method: request.method,
      headers,
      ...(request.method === 'GET' ? {} : {body: Buffer.concat(chunks)}),
    }))
    const payload = await out.text()
    response.writeHead(out.status, {'content-type': 'application/json', 'content-length': Buffer.byteLength(payload)})
    response.end(payload)
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  const {port} = server.address()
  const base = 'http://127.0.0.1:' + port
  try {
    const started = await fetch(base + '/api/cloud/device', {method: 'POST', headers: {'content-type': 'application/json'}, body: '{}'})
    const startBody = await started.json()
    assert.equal(startBody.verification_uri, 'https://spoolsf.com/cloud/device')
    const pending = await fetch(base + '/api/cloud/device/token', {
      method: 'POST', headers: {'content-type': 'application/json'},
      body: JSON.stringify({device_code: startBody.device_code}),
    })
    assert.equal((await pending.json()).error, 'authorization_pending')
    const refused = await fetch(base + '/api/cloud/device/confirm', {
      method: 'POST', headers: {'content-type': 'application/json'},
      body: JSON.stringify({user_code: startBody.user_code}),
    })
    assert.equal(refused.status, 401)
    const confirmed = await fetch(base + '/api/cloud/device/confirm', {
      method: 'POST',
      headers: {'content-type': 'application/json', cookie: 'spool_session=' + cookie},
      body: JSON.stringify({user_code: startBody.user_code}),
    })
    assert.equal(confirmed.status, 200)
    const issued = await fetch(base + '/api/cloud/device/token', {
      method: 'POST', headers: {'content-type': 'application/json'},
      body: JSON.stringify({device_code: startBody.device_code}),
    })
    const tokenBody = await issued.json()
    assert.equal(typeof tokenBody.device_token, 'string')
    const replay = await fetch(base + '/api/cloud/device/token', {
      method: 'POST', headers: {'content-type': 'application/json'},
      body: JSON.stringify({device_code: startBody.device_code}),
    })
    const replayText = await replay.text()
    assert.equal(replayText.includes(tokenBody.device_token), false)
    const linked = await fetch(base + '/api/cloud/link', {
      method: 'POST',
      headers: {'content-type': 'application/json', authorization: 'Bearer ' + tokenBody.device_token},
      body: JSON.stringify({factory_id: 'fac_1', pool_sha256: 'abc'}),
    })
    assert.equal(linked.status, 200)
  } finally {
    await new Promise(resolve => server.close(resolve))
  }
})

test('a stale epoch is refused', async () => {
  await signedIn()
  const {token} = await login()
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
  await signedIn()
  const {token} = await login()
  for (const key of ['vault', 'pairing', 'auth']) {
    const out = await call(checkpoint, 'POST', '/api/cloud/checkpoint', {
      token: token.body.device_token,
      body: {factory_id: 'fac_1', [key]: {secret: 'no'}},
    })
    assert.equal(out.status, 400, key)
  }
})

test('functions that open the store bundle the schema files', () => {
  const functions = JSON.parse(readFileSync(new URL('../vercel.json', import.meta.url))).functions
  for (const name of ['api/cloud/status.mjs', 'api/auth/github.mjs', 'api/billing/webhook.mjs']) {
    assert.equal(functions[name].includeFiles, 'cloud/{schema,auth}.sql', name)
  }
})
