/** What somebody gave the cloud, and how it ends. */
import assert from 'node:assert/strict'
import test from 'node:test'
import { hmac, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler as signout } from '../auth/signout.mjs'
import { POST as connect } from './connect.mjs'
import { POST as revoke } from './connect/revoke.mjs'
import { POST as link } from './link.mjs'
import { POST as logout } from './logout.mjs'
import { GET as resources } from './resources.mjs'
import { useStore } from './state.mjs'
import { GET as status } from './status.mjs'
import { POST as unlink } from './unlink.mjs'

const secret = 'session-test-secret-aaaaaaaaaaaaaaaa', origin = 'https://spoolsf.com'
process.env.SESSION_SECRET = secret
process.env.SPOOL_CLOUD_KMS_KEY ??= Buffer.alloc(32, 7).toString('base64')

/** Two people. Each has a browser and a computer that are signed in. */
async function world() {
  const store = useStore(memoryStore())
  for (const [id, name] of [['1', 'ann'], ['2', 'bob']]) {
    await store.upsertUser({ user_id: name, github_id: id, login: name, name })
    await store.createSession({ session_hash: sha256(name + '-web'), user_id: name, expires_at: Math.floor(Date.now() / 1000) + 600 })
    await store.saveInstallation({ user_id: name, installation_id: 'laptop', token_hash: sha256(name + '-computer') })
  }
  return store
}
const web = name => ({ cookie: `spool_session=${name}-web`, origin })
const computer = name => ({ authorization: `Bearer ${name}-computer` })
async function ask(route, who, body, method = 'POST') {
  const answer = await route(new Request(origin + '/api/auth/signout', {
    method, headers: { 'content-type': 'application/json', ...who }, ...(method === 'POST' ? { body: JSON.stringify(body) } : {}),
  }))
  return [answer.status, await answer.json()]
}

test('a connection that is taken back is gone, and only its owner can do that', async () => {
  const store = await world()
  const [, { id }] = await ask(connect, web('ann'), { provider: 'codex', token: 'a-key', name: 'My plan' })
  assert.deepEqual(await ask(revoke, web('bob'), { id }), [404, { error: 'unknown_connection' }])
  for (const who of [{}, computer('ann'), { ...web('ann'), origin: 'https://example.com' }]) {
    assert.deepEqual(await ask(revoke, who, { id }), [401, { error: 'signed_out' }])
  }
  assert.equal((await store.grants('ann')).length, 1)
  assert.deepEqual(await ask(revoke, web('ann'), { id }), [200, { revoked: true, id }])
  assert.deepEqual((await ask(resources, web('ann'), null, 'GET'))[1].resources, [])
  assert.deepEqual(await store.grants('ann'), [])
  assert.equal((await ask(revoke, web('ann'), { id }))[0], 404)
  assert.equal((await ask(revoke, web('ann'), {}))[0], 400)
})

for (const [where, who] of [['its computer', computer('ann')], ['the web', web('ann')]]) {
  test(`a factory that is unlinked from ${where} leaves nothing behind, and another account can link it`, async () => {
    const store = await world()
    const factory = { factory_id: 'fac_1', pool_sha256: 'a'.repeat(64) }, other = { ...factory, factory_id: 'fac_2' }
    for (const one of [factory, other]) assert.equal((await ask(link, computer('ann'), one))[0], 200)
    await store.takeLease({ user_id: 'ann', factory_id: 'fac_1', holder: 'laptop', epoch: 7 })
    await store.saveCheckpoint({ user_id: 'ann', factory_id: 'fac_1', body: '{}' })
    assert.equal((await ask(link, computer('bob'), factory))[1].error, 'taken')
    assert.deepEqual(await ask(unlink, computer('bob'), factory), [404, { error: 'unlinked' }])
    assert.equal((await ask(unlink, {}, factory))[0], 401)
    assert.equal((await ask(unlink, { ...web('ann'), origin: 'https://example.com' }, factory))[0], 401)

    assert.deepEqual(await ask(unlink, who, factory), [200, { unlinked: true, factory_id: 'fac_1' }])
    assert.deepEqual((await store.factories('ann')).map(row => row.factory_id), ['fac_2'])
    assert.deepEqual([await store.lease('ann', 'fac_1'), await store.checkpointOf('ann', 'fac_1')], [null, null])
    assert.equal((await ask(link, computer('bob'), factory))[0], 200)
  })
}

test('whoever lost a computer signs out everything at once, and nobody else', async () => {
  const store = await world()
  await store.createDevice({ device_hash: 'h', user_code: 'c', status: 'pending', expires_at: Math.floor(Date.now() / 1000) + 600 })
  await store.approveDevice('h', 'ann')
  const session = { session_hash: sha256('another-web'), user_id: 'ann', expires_at: Math.floor(Date.now() / 1000) + 600 }
  await store.createSession(session)
  const leave = signout({ env: { SESSION_SECRET: secret, SPOOL_TEST_STORE: 'memory' }, store })
  const csrf = name => ({ ...web(name), 'x-csrf-token': hmac(secret, `csrf:${name}-web`) })
  const signedIn = async name => [
    Boolean(await store.sessionByHash(sha256(name + '-web'), Date.now())), (await ask(status, computer(name), null, 'GET'))[0] !== 401,
  ]
  // One browser alone first. The others stay.
  assert.deepEqual(await ask(leave, csrf('bob'), {}), [200, { ok: true }])
  assert.deepEqual(await signedIn('bob'), [false, true])
  assert.deepEqual(await ask(leave, csrf('ann'), { everywhere: true }), [200, { ok: true }])
  assert.deepEqual(await signedIn('ann'), [false, false])
  assert.equal(await store.sessionByHash(session.session_hash, Date.now()), null)
  assert.equal(await store.deviceByHash('h', Date.now()), null, 'a code that was allowed would still sign a computer in')
  assert.deepEqual(await signedIn('bob'), [false, true])
})

test('a computer signs itself out, and the other ones stay', async () => {
  const store = await world()
  await store.saveInstallation({ user_id: 'ann', installation_id: 'desk', token_hash: sha256('desk-computer') })
  assert.equal((await ask(logout, web('ann'), {}))[0], 401)
  assert.deepEqual(await ask(logout, computer('ann'), {}), [200, { signed_out: true }])
  assert.deepEqual(await ask(logout, computer('ann'), {}), [401, { error: 'signed_out' }])
  assert.ok(await store.installationByToken(sha256('desk-computer')))
  assert.ok(await store.sessionByHash(sha256('ann-web'), Date.now()))
})
