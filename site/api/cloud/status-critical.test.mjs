import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as checkpoint} from './checkpoint.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'
import {GET as status} from './status.mjs'

async function call(handler, path, body) {
  const response = await handler(new Request('https://example.test/api/cloud/' + path, {
    method: body ? 'POST' : 'GET',
    headers: {authorization: 'Bearer owner', 'content-type': 'application/json'},
    body: JSON.stringify(body),
  }))
  assert.equal(response.status, 200)
  return response.json()
}

const save = jobs => call(checkpoint, 'checkpoint', {factory_id: 'first', jobs})

test.beforeEach(async t => {
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  await store.upsertUser({user_id: 'owner', github_id: 'owner'})
  await store.saveInstallation({user_id: 'owner', token_hash: sha256('owner')})
  await call(link, 'link', {factory_id: 'first', pool_sha256: 'abc'})
})

test('ready=1 ranks jobs by downstream work and names failed dependencies through the queue', async () => {
  await save([
    {id: 'a', status: 'queued'},
    {id: 'b', status: 'queued'},
    {id: 'c', status: 'queued', depends_on: ['b']},
    {id: 'd', status: 'queued', depends_on: ['c']},
    {id: 'x', status: 'failed'},
    {id: 'y', status: 'queued', depends_on: ['x']},
    {id: 'z', status: 'queued', depends_on: ['y']},
    {id: 'loop-1', status: 'queued', depends_on: ['loop-2']},
    {id: 'loop-2', status: 'queued', depends_on: ['loop-1']},
  ])
  const plain = await call(status, 'status')
  assert.ok(!('ready' in plain))
  assert.ok(!('failed_dependencies' in plain))
  assert.deepEqual(await call(status, 'status?ready=0'), plain)

  const {ready, failed_dependencies, ...rest} = await call(status, 'status?ready=1')
  assert.deepEqual(ready, [{id: 'b', unlocks: 2}, {id: 'a', unlocks: 0}])
  assert.deepEqual(failed_dependencies, [
    {id: 'y', failed: ['x']},
    {id: 'z', failed: ['x']},
  ])
  assert.deepEqual(rest, plain)
  assert.deepEqual(rest.progress.cycles, ['loop-1', 'loop-2'])
  assert.deepEqual(rest.progress.blocked, [{id: 'y', failed: ['x']}])
})
