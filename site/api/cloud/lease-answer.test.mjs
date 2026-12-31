/** What the website says of a computer that works: it speaks only to the lease, and that one is asked here as it is deployed. */
import assert from 'node:assert/strict'
import test from 'node:test'
import {standIn} from '../../../cloudflare/stand-in.mjs'
import {hmac, origin, sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {handler as account} from '../account.mjs'
import {POST as link} from './link.mjs'
import {GET as resources} from './resources.mjs'
import {useStore} from './state.mjs'
import {GET as status} from './status.mjs'
import {POST as writer} from './writer.mjs'

const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'

/** Somebody on Pro with a browser and a computer that is linked. `lease` is what answers from then on. */
async function world(t, lease) {
  let answers = standIn('lease-secret').fetch
  const kept = {fetch: globalThis.fetch, env: {...process.env}}
  Object.assign(process.env, {SESSION_SECRET: secret, SPOOL_LEASE_URL: 'https://lease.test', SPOOL_LEASE_TOKEN: 'lease-secret'})
  globalThis.fetch = (url, init) => answers(new Request(url, init))
  t.after(() => {
    globalThis.fetch = kept.fetch
    process.env = kept.env
    useStore(null)
  })
  const store = useStore(memoryStore())
  await store.upsertUser({user_id: 'ann', github_id: '1', login: 'ann', name: 'Ann'})
  await store.createSession({session_hash: sha256('web'), user_id: 'ann', expires_at: Math.floor(Date.now() / 1000) + 600})
  await store.saveInstallation({user_id: 'ann', installation_id: 'mac', token_hash: sha256('mac')})
  await store.saveEntitlement({user_id: 'ann', plan: 'pro', status: 'active'})
  const ask = async (route, path, headers, body) => {
    const reply = await route(new Request(origin + path, {
      method: body ? 'POST' : 'GET', headers: {'content-type': 'application/json', ...headers}, body: body && JSON.stringify(body),
    }))
    assert.equal(reply.status, 200, path)
    return reply.json()
  }
  const mac = {authorization: 'Bearer mac'}, web = {cookie: 'spool_session=web'}
  await ask(link, '/api/cloud/link', mac, {factory_id: 'one', pool_sha256: 'x'})
  answers = lease ?? answers
  return {
    store,
    beat: () => ask(writer, '/api/cloud/writer', mac, {factory_id: 'one', op: 'beat', host: 'laptop'}),
    status: async () => (await ask(status, '/api/cloud/status?factory_id=one', mac)).lease,
    factory: async () => (await ask(resources, '/api/cloud/resources', web)).factories[0],
    first: async () => (await ask(account({env: {SESSION_SECRET: secret}, store}), '/api/account', web)).onboarding,
  }
}

test('the website sees a computer that works, and until then asks for the first job on it', async t => {
  const {beat, status, factory, first} = await world(t)
  assert.equal(await status(), null)
  assert.deepEqual(await factory(), {
    factory_id: 'one', lease_epoch: null, has_checkpoint: false, failover: {ready: false, reasons: ['lease_missing', 'checkpoint_missing']},
  })
  const waits = await first()
  assert.equal(waits.next, 'start_job')
  assert.match(waits.explanation, /on the computer that you linked/)
  assert.doesNotMatch(waits.explanation, /cloud/)

  const {last_beat} = await beat()
  assert.deepEqual(await status(), {holder: 'laptop', epoch: 1, last_beat})
  // Its checkpoint is at the lease, and that does not say here whether there is one.
  assert.deepEqual(await factory(), {
    factory_id: 'one', lease_epoch: 1, has_checkpoint: null, failover: {ready: false, reasons: ['checkpoint_unknown']},
  })
  assert.equal((await first()).next, 'complete')
})

test('without an answer of the lease in time the website goes on with what it has', async t => {
  const deadlines = []
  const slow = request => new Promise((_, reject) => request.signal.addEventListener('abort', () => reject(request.signal.reason)))
  t.mock.method(AbortSignal, 'timeout', ms => {
    deadlines.push(ms)
    const deadline = new AbortController()
    setTimeout(() => deadline.abort(), 5)
    return deadline.signal
  })
  for (const lease of [slow, async () => { throw new TypeError('fetch failed') }, async () => new Response('busy', {status: 503}), async () => Response.json({error: 'no'}, {status: 401})]) {
    const {store, status, factory, first} = await world(t, lease)
    // A link may take longer.
    deadlines.length = 0
    assert.deepEqual([await status(), (await factory()).lease_epoch, (await first()).next], [null, null, 'start_job'])
    await store.takeLease({user_id: 'ann', factory_id: 'one', holder: 'ann', epoch: 4})
    assert.deepEqual([await status(), (await factory()).lease_epoch], [{holder: 'ann', epoch: 4}, 4])
    assert.ok(deadlines.length && deadlines.every(ms => ms <= 2000), deadlines.join())
  }
})
