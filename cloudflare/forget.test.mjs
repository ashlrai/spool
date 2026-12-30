/** The site and the lease together: what the lease keeps of a factory ends with its link. */
import assert from 'node:assert/strict'
import test from 'node:test'
import {POST as link} from '../site/api/cloud/link.mjs'
import {useStore} from '../site/api/cloud/state.mjs'
import {POST as unlink} from '../site/api/cloud/unlink.mjs'
import {POST as writer} from '../site/api/cloud/writer.mjs'
import {sha256} from '../site/lib/cloud.mjs'
import {memoryStore} from '../site/lib/store.mjs'
import {standIn} from './stand-in.mjs'

const factory = {factory_id: 'fac_1', pool_sha256: '0'.repeat(64)}

/** Two people with a computer each, and a lease. `out` can answer in place of it. */
async function world(t) {
  const store = useStore(memoryStore())
  for (const user_id of ['ann', 'bob']) {
    await store.upsertUser({user_id, github_id: user_id})
    await store.saveInstallation({user_id, token_hash: sha256(user_id)})
  }
  const lease = standIn('lease-secret'), real = globalThis.fetch, seen = {lease, store, out: null}
  globalThis.fetch = async (url, init) => seen.out ? seen.out() : lease.fetch(new Request(url, init))
  Object.assign(process.env, {SPOOL_LEASE_URL: 'https://lease.test', SPOOL_LEASE_TOKEN: 'lease-secret'})
  t.after(() => {
    useStore(null)
    globalThis.fetch = real
    delete process.env.SPOOL_LEASE_URL
    delete process.env.SPOOL_LEASE_TOKEN
  })
  return seen
}

async function ask(route, who, body) {
  const answer = await route(new Request('https://spoolsf.com/api/cloud/any', {
    method: 'POST', headers: {authorization: 'Bearer ' + who, 'content-type': 'application/json'}, body: JSON.stringify(body),
  }))
  return [answer.status, await answer.json()]
}

/** A checkpoint with one job at the lease. */
async function work(who) {
  const mine = {factory_id: factory.factory_id, host: 'laptop', epoch: 1}, head = '{}', job = '{"id":"job"}'
  await ask(writer, who, {...mine, op: 'beat'})
  await ask(writer, who, {...mine, op: 'put_parts', parts: {[sha256(head)]: head, [sha256(job)]: job}})
  const saved = await ask(writer, who, {...mine, op: 'save_checkpoint', records: {head: sha256(head), 'jobs/job': sha256(job)}})
  assert.deepEqual(saved, [200, {stored: true}])
}
const kept = ({lease}) => lease.storages.get(factory.factory_id)?.kept.size ?? 0

test('nothing of an unlinked factory stays at the lease', async t => {
  const seen = await world(t)
  await ask(link, 'ann', factory)
  await work('ann')
  assert.deepEqual(await ask(unlink, 'bob', factory), [404, {error: 'unlinked'}])
  assert.ok(kept(seen) > 0, 'only its owner ends it')

  // While the lease is away, nobody hears that all is gone, and the factory stays linked.
  for (const out of [async () => { throw new TypeError('away') }, async () => Response.json({error: 'broken'}, {status: 500})]) {
    seen.out = out
    assert.deepEqual(await ask(unlink, 'ann', factory), [503, {error: 'still_kept'}])
    assert.equal((await seen.store.factories('ann')).length, 1)
  }
  seen.out = null
  assert.deepEqual(await ask(unlink, 'ann', factory), [200, {unlinked: true, factory_id: 'fac_1'}])
  assert.equal(kept(seen), 0)
})

test('a factory begins empty for the account that links it, and is not emptied again', async t => {
  const seen = await world(t)
  await seen.store.addFactory({user_id: 'ann', ...factory})
  await work('ann')
  assert.deepEqual(await ask(link, 'bob', factory), [409, {error: 'taken'}])
  assert.equal((await ask(link, 'ann', {...factory, pool_sha256: '1'.repeat(64)}))[0], 200)
  assert.ok(kept(seen) > 0, 'it was linked all the time')

  await seen.store.dropFactory('ann', factory.factory_id)
  seen.out = async () => { throw new TypeError('away') }
  assert.deepEqual(await ask(link, 'bob', factory), [503, {error: 'still_kept'}])
  assert.deepEqual(await seen.store.factories('bob'), [])
  seen.out = null
  assert.equal((await ask(link, 'bob', factory))[0], 200)
  assert.equal(kept(seen), 0)
  assert.deepEqual(await ask(writer, 'bob', {factory_id: 'fac_1', op: 'load_checkpoint'}), [200, {checkpoint: null}])
})

test('without a lease, or with an older one, a factory can be linked and unlinked', async t => {
  const seen = await world(t)
  seen.out = async () => Response.json({error: 'unknown action'}, {status: 400})
  assert.equal((await ask(link, 'ann', factory))[0], 200)
  assert.deepEqual(await ask(unlink, 'ann', factory), [200, {unlinked: true, factory_id: 'fac_1'}])
  assert.equal((await ask(link, 'ann', factory))[0], 200)
  delete process.env.SPOOL_LEASE_URL
  assert.equal((await ask(unlink, 'ann', factory))[0], 200)
  assert.equal((await ask(link, 'ann', factory))[0], 200)
})
