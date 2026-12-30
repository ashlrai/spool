import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as checkpoint} from './checkpoint.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'
import {GET as status} from './status.mjs'

const now = 1_800_000_000
const empty = {stalled: [], cycles: [], blocked: [], ignored: 0}
const noOutcomes = {verified: 0, waiting: 0, reverted: 0, ignored: 0, charged: false}

function pr(id, merged_at, fields = {}) {
  return {type: 'pull_request', id, merged_at, checks_passed: true, ...fields}
}

async function call(handler, path, {body, user = 'owner', expected = 200} = {}) {
  const response = await handler(new Request('https://example.test/api/cloud/' + path, {
    method: body ? 'POST' : 'GET',
    headers: {authorization: 'Bearer ' + user, 'content-type': 'application/json'},
    body: JSON.stringify(body),
  }))
  assert.equal(response.status, expected)
  return response.json()
}

const save = parts => call(checkpoint, 'checkpoint', {body: {factory_id: 'first', ...parts}})

test.beforeEach(async t => {
  t.mock.method(Date, 'now', () => now * 1000)
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  await store.upsertUser({user_id: 'owner', github_id: 'owner'})
  await store.saveInstallation({user_id: 'owner', token_hash: sha256('owner')})
  await call(link, 'link', {body: {factory_id: 'first', pool_sha256: 'abc'}})
})

test('status reports stalled, cyclic and dependency-blocked jobs, and outcomes stay', async () => {
  await save({
    receipts: [pr('recent-change', now - 60)],
    jobs: [
      {id: 'stalled-job', status: 'running', started_at: now - 600, last_heartbeat_at: now},
      {id: 'busy-job', status: 'running', started_at: now - 400, last_progress_at: now - 10},
      {id: 'cycle-a', status: 'waiting', depends_on: ['cycle-b']},
      {id: 'cycle-b', status: 'waiting', depends_on: ['cycle-a']},
      {id: 'held-job', status: 'waiting', depends_on: ['failed-job']},
      {id: 'failed-job', status: 'failed'},
      null,
    ],
  })
  const report = await call(status, 'status')
  assert.deepEqual(report.progress, {
    stalled: [{id: 'stalled-job', idle_seconds: 600}],
    cycles: ['cycle-a', 'cycle-b'],
    blocked: [{id: 'held-job', failed: ['failed-job']}],
    ignored: 1,
  })
  assert.deepEqual(report.outcomes, {...noOutcomes, waiting: 1})
  assert.doesNotMatch(JSON.stringify(report.progress), /status|depends_on|_at|recent-change/)
})

test('without a checkpoint or a jobs array, progress is empty', async () => {
  assert.deepEqual((await call(status, 'status')).progress, empty)
  await save({receipts: []})
  assert.deepEqual((await call(status, 'status')).progress, empty)
})

test('a running job stalls on its latest activity, longest idle first, ties by id', async () => {
  await save({jobs: [
    {id: 'job-b', status: 'running', started_at: now - 500},
    {id: 'job-a', status: 'running', started_at: now - 500},
    {id: 'newer', status: 'running', started_at: now - 900, checkpoint_at: now - 400},
    {id: 'beats-only', status: 'running', last_heartbeat_at: now},
    {id: 'future', status: 'running', started_at: now + 100, last_progress_at: now + 50},
    {id: 'waiting-job', status: 'waiting', started_at: now - 9000},
  ]})
  const report = await call(status, 'status')
  assert.deepEqual(report.progress.stalled, [
    {id: 'job-a', idle_seconds: 500},
    {id: 'job-b', idle_seconds: 500},
    {id: 'newer', idle_seconds: 400},
  ])
})

test('jobs downstream of a cycle count too; finished and unknown ids never block', async () => {
  await save({jobs: [
    {id: 'x', status: 'running', started_at: now, depends_on: ['y']},
    {id: 'y', status: 'waiting', depends_on: ['x']},
    {id: 'z', status: 'waiting', depends_on: ['x']},
    {id: 'w', status: 'waiting', depends_on: ['z']},
    {id: 'self', status: 'waiting', depends_on: ['self']},
    {id: 'after-merge', status: 'waiting', depends_on: ['merged-job', 'checked-job']},
    {id: 'merged-job', status: 'done'},
    {id: 'checked-job', status: 'verified'},
    {id: 'ghost', status: 'waiting', depends_on: ['missing-job']},
  ]})
  const report = await call(status, 'status')
  assert.deepEqual(report.progress.cycles, ['self', 'w', 'x', 'y', 'z'])
  assert.deepEqual(report.progress.blocked, [])
})

test('a job blocked by several failed dependencies lists each of them', async () => {
  await save({jobs: [
    {id: 'held', status: 'waiting', depends_on: ['bad-2', 'bad-1', 'fine']},
    {id: 'bad-1', status: 'failed'},
    {id: 'bad-2', status: 'failed'},
    {id: 'fine', status: 'verified'},
    {id: 'ok', status: 'waiting', depends_on: ['fine']},
  ]})
  const report = await call(status, 'status')
  assert.deepEqual(report.progress.blocked, [{id: 'held', failed: ['bad-1', 'bad-2']}])
})

test('malformed entries are counted while the rest still report', async () => {
  await save({jobs: [
    'not-a-job',
    {id: ''},
    {id: 'no-status'},
    {id: 'dup', status: 'waiting'},
    {id: 'dup', status: 'waiting'},
    {id: 'deps-not-list', status: 'waiting', depends_on: 'other'},
    {id: 'bad-dep', status: 'waiting', depends_on: [null]},
    {id: 'ok', status: 'running', started_at: now - 500},
  ]})
  const report = await call(status, 'status')
  assert.equal(report.progress.ignored, 6)
  assert.deepEqual(report.progress.stalled, [{id: 'ok', idle_seconds: 500}])
})
