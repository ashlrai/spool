import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as checkpoint} from './checkpoint.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'
import {GET as status} from './status.mjs'

const now = 1_800_000_000
const noSpan = {count: 0, median_seconds: null, max_seconds: null}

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

test('status?lead_time=1 measures delivery from pull request to install, and the rest stays', async () => {
  await save({receipts: [
    pr('installed', now - 900, {opened_at: now - 1000, released_at: now - 700, installed_at: now - 400}),
    pr('merged-only', now - 500, {opened_at: now - 800}),
    pr('undone', now - 550, {opened_at: now - 600, reverted_at: now - 450}),
  ]})
  const report = await call(status, 'status?lead_time=1')
  assert.deepEqual(report.lead_time.open_to_merge, {count: 2, median_seconds: 200, max_seconds: 300})
  assert.deepEqual(report.lead_time.merge_to_release, {count: 1, median_seconds: 200, max_seconds: 200})
  assert.deepEqual(report.lead_time.release_to_install, {count: 1, median_seconds: 300, max_seconds: 300})
  assert.deepEqual(report.lead_time.open_to_install, {count: 1, median_seconds: 600, max_seconds: 600})
  assert.equal(report.lead_time.reverted, 1)
  assert.equal(report.lead_time.ignored, 0)
  const plain = await call(status, 'status')
  assert.ok(!('lead_time' in plain))
  const {lead_time, ...rest} = report
  assert.deepEqual(rest, plain)
})

test('without a checkpoint or a receipts array, lead time is empty', async () => {
  const empty = {
    open_to_merge: noSpan, merge_to_release: noSpan,
    release_to_install: noSpan, open_to_install: noSpan,
    ignored: 0, reverted: 0,
  }
  assert.deepEqual((await call(status, 'status?lead_time=1')).lead_time, empty)
  await save({})
  assert.deepEqual((await call(status, 'status?lead_time=1')).lead_time, empty)
  await save({receipts: []})
  assert.deepEqual((await call(status, 'status?lead_time=1')).lead_time, empty)
})

test('unusable and reverted receipts are counted, only the first of an id, and missing endpoints skip a span', async () => {
  await save({receipts: [
    pr('unmerged', null, {opened_at: now - 900}),
    pr('future', now + 1, {opened_at: now - 900}),
    pr('backwards', now - 900, {opened_at: now - 800}),
    pr('backward-gap', now - 900, {released_at: now - 950}),
    pr('bad-time', now - 900, {released_at: 'soon'}),
    pr('bad-revert', now - 900, {reverted_at: now - 950}),
    pr('failed', now - 900, {opened_at: now - 950, checks_passed: false}),
    'not-a-receipt',
    pr('partial', now - 700, {released_at: now - 500}),
    pr('partial', now - 600, {opened_at: now - 650}),
  ]})
  const report = await call(status, 'status?lead_time=1')
  assert.equal(report.lead_time.ignored, 7)
  assert.equal(report.lead_time.reverted, 0)
  assert.deepEqual(report.lead_time.merge_to_release, {count: 1, median_seconds: 200, max_seconds: 200})
  assert.deepEqual(report.lead_time.open_to_merge, noSpan)
  assert.deepEqual(report.lead_time.open_to_install, noSpan)
})
