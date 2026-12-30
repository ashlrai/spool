import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as checkpoint} from './checkpoint.mjs'
import {POST as lease} from './lease.mjs'
import {POST as link} from './link.mjs'
import {cloudStore, useStore} from './state.mjs'
import {GET as status} from './status.mjs'

const now = 1_800_000_000
const week = 7 * 86_400
const empty = {verified: 0, waiting: 0, reverted: 0, ignored: 0, charged: false}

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

const linkFactory = (factory_id, user) => call(link, 'link', {user, body: {factory_id, pool_sha256: 'abc'}})
const save = (receipts, factory_id = 'first') => call(checkpoint, 'checkpoint', {body: {factory_id, receipts}})

test.beforeEach(async t => {
  t.mock.method(Date, 'now', () => now * 1000)
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  for (const user_id of ['owner', 'other']) {
    await store.upsertUser({user_id, github_id: user_id})
    await store.saveInstallation({user_id, token_hash: sha256(user_id)})
  }
  await linkFactory('first')
})

test('status reports checkpoint outcomes without charging or returning receipts', async () => {
  await save([
    pr('old-change', now - 2 * week),
    pr('recent-change', now - 60),
    pr('undone-change', now - 2 * week, {reverted_at: now - week}),
    {job: 'legacy-job'},
  ])
  const report = await call(status, 'status')
  assert.deepEqual(report.outcomes, {verified: 1, waiting: 1, reverted: 1, ignored: 1, charged: false})
  assert.doesNotMatch(JSON.stringify(report), /receipts|old-change|recent-change|undone-change|legacy-job/)
})

test('checked merges count once and the last second of the seven-day window still allows a revert', async () => {
  const late = pr(1, now - week - 1, {reverted_at: now})
  await save([
    late, late,
    pr(2, now - week),
    pr(3, now - week, {reverted_at: now}),
    pr(4, now, {reverted_at: now + 1}),
    pr(5, now + 1),
    pr(6, null),
    pr(7, 0, {checks_passed: false}),
  ])
  const report = await call(status, 'status')
  assert.deepEqual(report.outcomes, {...empty, verified: 1, waiting: 2, reverted: 1})
})

test('malformed receipts are ignored without hiding a valid merge', async () => {
  const malformed = [
    null, pr(' ', 0), pr(true, 0), pr(1, -1), pr(1, '0'), pr(1, 0.5),
    pr(1, 0, {checks_passed: 1}), pr(1, 1, {reverted_at: 0}), pr(1, 0, {reverted_at: '1'}),
  ]
  await save([...malformed, pr(1, 0, {reverted_at: null})])
  const report = await call(status, 'status')
  assert.deepEqual(report.outcomes, {...empty, verified: 1, ignored: malformed.length})
})

test('status selects the owned factory for both outcomes and lease, defaulting to the first', async () => {
  await linkFactory('second')
  assert.deepEqual((await call(status, 'status?factory_id=second')).outcomes, empty)
  await save([pr(1, now)], 'second')
  // Taking a lease needs a hosted plan. Linking alone is not enough.
  await (await cloudStore()).saveEntitlement({user_id: 'owner', plan: 'pro', status: 'active'})
  await call(lease, 'lease', {body: {factory_id: 'second', epoch: 2}})
  const selected = await call(status, 'status?factory_id=second')
  assert.equal(selected.link.factory_id, 'second')
  assert.equal(selected.lease.epoch, 2)
  assert.deepEqual(selected.outcomes, {...empty, waiting: 1})
  const first = await call(status, 'status')
  assert.equal(first.link.factory_id, 'first')
  assert.equal(first.lease, null)
  assert.deepEqual(first.outcomes, empty)
})

test('status refuses a factory linked only to another user', async () => {
  await linkFactory('third', 'other')
  const refused = await call(status, 'status?factory_id=third', {expected: 400})
  assert.deepEqual(refused, {error: 'unlinked'})
})
