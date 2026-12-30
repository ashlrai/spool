import test from 'node:test'
import assert from 'node:assert/strict'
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
