import test from 'node:test'
import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {readFileSync} from 'node:fs'
import {POST as device} from './cloud/device.mjs'
import {POST as tokenPost} from './cloud/device/token.mjs'
import {POST as confirmPost} from './cloud/device/confirm.mjs'
import {POST as link} from './cloud/link.mjs'
import {GET as status} from './cloud/status.mjs'
import {POST as heartbeat} from './cloud/heartbeat.mjs'
import {POST as lease} from './cloud/lease.mjs'
import {POST as writer} from './cloud/writer.mjs'
import {GET as checkpointGet, POST as checkpoint} from './cloud/checkpoint.mjs'
import {GET as grantsGet, POST as grantsPost} from './cloud/grants.mjs'
import {useStore} from './cloud/state.mjs'
import {sha256} from '../lib/cloud.mjs'
import {memoryStore} from '../lib/store.mjs'

process.env.SESSION_SECRET ??= 'session-test-secret-aaaaaaaaaaaaaaaa'

const origin = 'https://spoolsf.com'
const cookie = 'sessioncookievaluefortest'
const routes = [
  ['POST', '/api/cloud/device', device],
  ['POST', '/api/cloud/device/token', tokenPost],
  ['POST', '/api/cloud/device/confirm', confirmPost],
  ['POST', '/api/cloud/link', link],
  ['GET', '/api/cloud/status', status],
  ['POST', '/api/cloud/heartbeat', heartbeat],
  ['POST', '/api/cloud/lease', lease],
  ['POST', '/api/cloud/writer', writer],
  ['POST', '/api/cloud/checkpoint', checkpoint],
  ['GET', '/api/cloud/checkpoint', checkpointGet],
]
const leaks = ['vault', 'SESSION_SECRET', process.env.SESSION_SECRET, 'provider_token', 'gho_', 'sess_test']

function req(method, path, {body, token, cookie: session, ip = '203.0.113.7', from = origin} = {}) {
  const headers = {origin: from, 'content-type': 'application/json', 'x-vercel-forwarded-for': ip}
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
  const store = useStore(memoryStore())
  await store.upsertUser({user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'})
  await store.createSession({
    session_hash: sha256(cookie),
    user_id: 'usr_test',
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  })
  return store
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

test('each route of the contract answers to the method that Vercel calls', async () => {
  useStore(memoryStore())
  for (const [method, path, handler] of routes) {
    const out = await handler(req(method, path))
    assert.ok([200, 400, 401].includes(out.status), path + ' ' + out.status)
    assert.equal((await handler(req(method === 'GET' ? 'POST' : 'GET', path))).status, 405, path)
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

test('confirm binds a real session and the token is stored hashed', async t => {
  t.mock.timers.enable({apis: ['Date'], now: Date.now()})
  const store = await signedIn()
  const {started, confirmed, token} = await login()
  assert.equal(started.body.verification_uri, 'https://spoolsf.com/cloud/device')
  assert.equal(confirmed.status, 200)
  assert.equal(token.status, 200)
  assert.equal(typeof token.body.device_token, 'string')
  noSecrets(token.text)
  const issued = token.body.device_token
  assert.equal((await store.installationByToken(sha256(issued))).user_id, 'usr_test')
  assert.equal(await store.installationByToken(issued), null)
  t.mock.timers.tick(61_000)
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
    const other = await fetch(base + '/api/cloud/device/token', {
      method: 'POST', headers: {'content-type': 'application/json'},
      body: JSON.stringify({device_code: startBody.user_code}),
    })
    assert.deepEqual(await other.json(), {error: 'expired'})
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

test('a device code gives one token, also to two that ask at once, and again for a minute if the answer got lost', async t => {
  t.mock.timers.enable({apis: ['Date'], now: Date.now()})
  const store = await signedIn()
  const computers = new Set()
  t.mock.method(store, 'saveInstallation', row => computers.add(JSON.stringify(row)))
  const started = await call(device, 'POST', '/api/cloud/device')
  const ask = () => call(tokenPost, 'POST', '/api/cloud/device/token', {body: {device_code: started.body.device_code}})
  const confirm = () => call(confirmPost, 'POST', '/api/cloud/device/confirm', {body: {user_code: ' ' + started.body.user_code.toUpperCase()}, cookie})
  assert.equal((await ask()).body.error, 'authorization_pending')
  assert.equal((await confirm()).status, 200)
  const [first, second] = await Promise.all([ask(), ask()])
  assert.match(first.body.device_token, /^[0-9a-f]{32,}$/)
  assert.deepEqual(second.body, first.body)
  t.mock.timers.tick(55_000)
  assert.deepEqual((await ask()).body, first.body)
  // It is one sign-in, whoever got which answer.
  assert.equal(computers.size, 1)
  // It cannot be confirmed again, and each answer after the first one leaves the end where it was.
  assert.equal((await confirm()).status, 404)
  t.mock.timers.tick(6_000)
  assert.equal((await ask()).body.error, 'expired')
  assert.equal(computers.size, 1)
})

test('after a sign-out everywhere a code gives its token no more', async () => {
  const store = await signedIn()
  const {started} = await login()
  await store.signOutAll('usr_test')
  const again = await call(tokenPost, 'POST', '/api/cloud/device/token', {body: {device_code: started.body.device_code}})
  assert.deepEqual(again.body, {error: 'expired'})
})

test('nobody can try many codes, and one address does not lock out another', async () => {
  await signedIn()
  const from = async (path, count, options) => {
    const handler = path.endsWith('confirm') ? confirmPost : path.endsWith('token') ? tokenPost : device
    const all = []
    for (let i = 0; i < count; i++) all.push((await call(handler, 'POST', path, options)).status)
    return all.filter(status => status !== 429).length
  }
  const now = Date.now
  Date.now = () => 1_800_000_000_000
  try {
    const store = useStore(memoryStore())
    await store.upsertUser({user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'})
    await store.createSession({session_hash: sha256(cookie), user_id: 'usr_test', expires_at: 1_800_003_600})
    assert.equal(await from('/api/cloud/device', 30), 20)
    assert.equal(await from('/api/cloud/device', 1, {ip: '203.0.113.8'}), 1)
    assert.equal(await from('/api/cloud/device/confirm', 30, {body: {user_code: '00000000'}, cookie}), 10)
    // Another address does not help who is signed in as the same person.
    assert.equal(await from('/api/cloud/device/confirm', 1, {body: {user_code: '00000000'}, cookie, ip: '203.0.113.8'}), 0)
    // A command that waits asks every five seconds.
    assert.equal(await from('/api/cloud/device/token', 12, {body: {device_code: 'no'}}), 12)
    Date.now = () => 1_800_000_060_000
    assert.equal(await from('/api/cloud/device', 1), 1)
  } finally { Date.now = now }
})

test('only the page of the site can confirm a code', async () => {
  await signedIn()
  const {body: {user_code}} = await call(device, 'POST', '/api/cloud/device')
  const out = await call(confirmPost, 'POST', '/api/cloud/device/confirm', {body: {user_code}, cookie, from: 'https://example.com'})
  assert.equal(out.status, 403)
})

test('a database that does not answer never looks like a sign-out', async () => {
  const store = await signedIn()
  const {token} = await login()
  const {error} = console
  console.error = () => {}
  try {
    store.installationByToken = async () => { throw Object.assign(new Error('store'), {code: 'line'}) }
    for (const [method, path, handler] of routes.slice(3)) {
      const out = await call(handler, method, path, {token: token.body.device_token, body: {}})
      assert.deepEqual([out.status, out.body], [503, {error: 'unavailable'}], path)
    }
    useStore(null)
    assert.equal((await call(device, 'POST', '/api/cloud/device')).status, 503)
  } finally { console.error = error }
})

test('a stale epoch is refused', async () => {
  const store = await signedIn()
  await store.saveEntitlement({user_id: 'usr_test', plan: 'pro', status: 'active'})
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
