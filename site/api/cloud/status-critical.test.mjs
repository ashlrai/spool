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

test('only the first valid job counts and every dependency must be known and finished', async () => {
  await save([
    null,
    {id: 'root', status: 'failed', depends_on: [null]},
    {id: 'root', status: 'queued', depends_on: [1, '1']},
    {id: 'root', status: 'failed'},
    {id: 1, status: 'verified'},
    {id: '1', status: 'done'},
    {id: 'unknown', status: 'queued', depends_on: ['missing']},
    {id: 'left', status: 'running', depends_on: ['root']},
    {id: 'right', status: 'queued', depends_on: ['root', 'root']},
    {id: 'both', status: 'queued', depends_on: ['left', 'right']},
    {id: 'complete', status: 'done', depends_on: ['root']},
    {id: 'cycle', status: 'queued', depends_on: ['back']},
    {id: 'back', status: 'verified', depends_on: ['cycle']},
  ])
  const report = await call(status, 'status?ready=1')
  assert.equal(report.progress.ignored, 3)
  assert.deepEqual(report.ready, [{id: 'root', unlocks: 3}])
  assert.deepEqual(report.failed_dependencies, [])
})

test('failed and canceled ancestors appear once per queued job, even through a cycle', async () => {
  await save([
    {id: 'z', status: 'queued', depends_on: [3, 'bad']},
    {id: 3, status: 'queued', depends_on: ['z', 'middle']},
    {id: 'middle', status: 'waiting', depends_on: ['bad', 2, 2]},
    {id: 'bad', status: 'failed'},
    {id: 2, status: 'canceled'},
  ])
  const report = await call(status, 'status?ready=1')
  assert.deepEqual(report.ready, [])
  assert.deepEqual(report.failed_dependencies, [
    {id: 3, failed: [2, 'bad']},
    {id: 'z', failed: [2, 'bad']},
  ])
})

test('a chain longer than the call stack carries both unlocks and failures', async () => {
  const jobs = [{id: 0, status: 'queued'}, {id: 'bad', status: 'failed'}]
  for (let id = 1; id <= 12_000; id++) {
    jobs.push({id, status: 'waiting', depends_on: id === 1 ? [0, 'bad'] : [id - 1]})
  }
  jobs.push({id: 'end', status: 'queued', depends_on: [12_000]})
  await save(jobs)
  const report = await call(status, 'status?ready=1')
  assert.deepEqual(report.ready, [{id: 0, unlocks: 12_001}])
  assert.deepEqual(report.failed_dependencies, [{id: 'end', failed: ['bad']}])
})

test('ready breaks ties by id and keeps the first 20 after ranking', async () => {
  const jobs = Array.from({length: 20}, (_, i) => ({id: 20 - i, status: 'queued'}))
  await save([
    ...jobs,
    {id: 'first', status: 'queued'},
    {id: 'last', status: 'queued', depends_on: ['first']},
    {id: '1', status: 'queued'},
  ])
  const report = await call(status, 'status?ready=1')
  assert.deepEqual(report.ready, [
    {id: 'first', unlocks: 1},
    ...Array.from({length: 19}, (_, i) => ({id: i + 1, unlocks: 0})),
  ])
})

test('ready=1 returns empty lists without a checkpoint or jobs array', async () => {
  async function checkEmpty() {
    const report = await call(status, 'status?ready=1')
    assert.deepEqual(report.ready, [])
    assert.deepEqual(report.failed_dependencies, [])
  }
  await checkEmpty()
  await save({})
  await checkEmpty()
})
