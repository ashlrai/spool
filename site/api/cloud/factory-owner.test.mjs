import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'
import {POST as writer} from './writer.mjs'

/** Two people with a computer each. A device token is the name of its person. */
async function two(t) {
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  for (const user_id of ['first', 'second']) {
    await store.upsertUser({user_id, github_id: user_id})
    await store.saveInstallation({user_id, token_hash: sha256(user_id)})
  }
  const ask = (route, path) => async (who, body) => {
    const reply = await route(new Request('https://spoolsf.com/api/cloud/' + path, {
      method: 'POST',
      headers: {authorization: 'Bearer ' + who, 'content-type': 'application/json'},
      body: JSON.stringify(body),
    }))
    return [reply.status, await reply.json()]
  }
  return {store, link: ask(link, 'link'), writer: ask(writer, 'writer')}
}

const pool_sha256 = '0'.repeat(64)

test('a factory stays with the account that linked it', async t => {
  const {store, link, writer} = await two(t)
  const mine = {factory_id: 'fac_1', pool_sha256}
  assert.equal((await link('first', mine))[0], 200)
  assert.deepEqual(await link('second', mine), [409, {error: 'taken'}])
  assert.deepEqual(await store.factories('second'), [])
  assert.deepEqual(await writer('second', {factory_id: 'fac_1', op: 'load_checkpoint'}), [400, {error: 'unlinked'}])

  // Its own account links it again after each change of the pool.
  assert.equal((await link('first', {...mine, pool_sha256: '1'.repeat(64)}))[0], 200)
  assert.equal((await store.factories('first'))[0].pool_sha256, '1'.repeat(64))
  assert.equal((await link('second', {...mine, factory_id: 'fac_2'}))[0], 200)
})

test('the ID of a factory is one plain word, because it is a part of an address', async t => {
  const {store, link} = await two(t)
  for (const factory_id of ['../fac_1', 'fac_1?', 'fac_1#a', 'a/b', 'a b', '..', 'ä', 'a'.repeat(129), 7, ['fac_1']]) {
    assert.deepEqual(await link('first', {factory_id, pool_sha256}), [400, {error: 'factory_id'}], String(factory_id))
  }
  assert.deepEqual(await store.factories('first'), [])
  assert.equal((await link('first', {factory_id: 'A-1_b', pool_sha256}))[0], 200)
})
