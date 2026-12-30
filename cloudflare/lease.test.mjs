import test from 'node:test'
import assert from 'node:assert/strict'
import {turn} from './brain.mjs'
import {accept} from './checkpoint.mjs'
import {apply, empty} from './lease.mjs'

test('a quiet laptop lets the standby claim the next epoch', () => {
  let book = empty()
  book = apply(book, {op: 'beat', host: 'laptop'}, 100).book
  const early = apply(book, {op: 'claim', host: 'standby'}, 120)
  assert.equal(early.ok, false)
  const claimed = apply(book, {op: 'claim', host: 'standby'}, 125)
  assert.equal(claimed.ok, true)
  assert.equal(claimed.book.holder, 'standby')
  assert.equal(claimed.book.epoch, 2)
})

test('a stale epoch cannot dispatch, and a job starts once', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  book = apply(book, {op: 'claim', host: 'standby'}, 130).book
  const stale = apply(book, {op: 'dispatch', host: 'standby', epoch: 1, job: 'fix'}, 131)
  assert.equal(stale.error, 'stale epoch cannot dispatch')
  const first = apply(book, {op: 'dispatch', host: 'standby', epoch: 2, job: 'fix'}, 131)
  assert.equal(first.ok, true)
  const again = apply(first.book, {op: 'dispatch', host: 'standby', epoch: 2, job: 'fix'}, 132)
  assert.equal(again.error, 'the same job is not started twice for one epoch')
})

test('the standby runs each queued job once', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  book = apply(book, {op: 'claim', host: 'standby'}, 130).book
  const checkpoint = {queue: [{id: 'fix', status: 'queued'}, {id: 'done', status: 'merged'}]}
  const first = turn(book, checkpoint, {}, 131)
  assert.deepEqual(first.started, ['fix'])
  assert.equal(first.receipts.fix.ran, true)
  const second = turn(first.book, checkpoint, first.receipts, 136)
  assert.deepEqual(second.started, [])
})

test('a laptop that still holds the lease starts nothing', () => {
  const book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  const ran = turn(book, {queue: [{id: 'fix', status: 'queued'}]}, {}, 101)
  assert.deepEqual(ran.started, [])
})

test('a checkpoint keeps the queue and refuses the vault', () => {
  const kept = accept({factory_id: 'one', queue: [{id: 'fix', status: 'queued'}]})
  assert.equal(kept.ok, true)
  const refused = accept({factory_id: 'one', vault: {key: 'no'}})
  assert.equal(refused.ok, false)
  assert.equal(refused.key, 'vault')
})

test('handback waits for a confirmed checkpoint', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  book = apply(book, {op: 'claim', host: 'standby'}, 130).book
  const early = apply(book, {op: 'handback', host: 'laptop'}, 140)
  assert.equal(early.error, 'handback waits for a confirmed checkpoint')
  book = apply(book, {op: 'checkpoint'}, 141).book
  const back = apply(book, {op: 'handback', host: 'laptop'}, 142)
  assert.equal(back.ok, true)
  assert.equal(back.book.holder, 'laptop')
  assert.equal(back.book.epoch, 3)
})
