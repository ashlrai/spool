import test from 'node:test'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {apply, empty} from './lease.mjs'
import {standIn} from './stand-in.mjs'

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

/** One factory at the lease as it is deployed. */
function factory() {
  const {fetch, storages} = standIn('secret')
  const ask = async (body, token = 'secret') => {
    const answer = await fetch(new Request('https://lease.invalid/lease/one', {
      method: 'POST', headers: {authorization: 'Bearer ' + token}, body: JSON.stringify(body),
    }))
    return answer.json()
  }
  return {ask, kept: () => storages.get('one').kept}
}
const hash = text => createHash('sha256').update(text).digest('hex')
const records = texts => Object.fromEntries(Object.entries(texts).map(([name, text]) => [name, hash(text)]))
const parts = texts => Object.fromEntries(Object.values(texts).map(text => [hash(text), text]))

test('only a computer that asks for it takes over, and nothing counts as started before', async t => {
  t.mock.timers.enable({apis: ['Date'], now: 1_000_000})
  const {ask} = factory()
  assert.deepEqual(await ask({op: 'status'}, 'wrong'), {error: 'signed_out'})
  await ask({op: 'beat', host: 'laptop'})
  t.mock.timers.tick(3600_000)
  let book = await ask({op: 'beat', host: 'standby'})
  assert.deepEqual([book.holder, book.at - book.last_beat, book.other], ['laptop', 3600, book.at])
  book = await ask({op: 'claim', host: 'standby'})
  assert.deepEqual([book.holder, book.epoch, book.started, book.checkpoint], ['standby', 2, [], false])
  const mine = await ask({op: 'dispatch', host: 'standby', epoch: 2, job: 'fix'})
  assert.deepEqual(mine.started, ['fix'])
})

test('a standby that is gone does not keep the laptop out, and one whose laptop was stopped does nothing', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  const stopped = apply(book, {op: 'beat', host: 'laptop', works: false}, 100).book
  assert.equal(apply(stopped, {op: 'claim', host: 'standby'}, 900).error, 'somebody stopped the work on the laptop')
  book = apply(book, {op: 'claim', host: 'standby'}, 130).book
  assert.equal(apply(book, {op: 'claim', host: 'laptop'}, 140).error, 'the holder is not offline')
  assert.deepEqual([apply(book, {op: 'claim', host: 'laptop'}, 155).book].map(({holder, epoch}) => [holder, epoch]), [['laptop', 3]])
})

test('a laptop without the lease says whether somebody ended the work on it', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  book = apply(book, {op: 'claim', host: 'standby'}, 130).book
  book = apply(book, {op: 'beat', host: 'laptop', works: false}, 131).book
  assert.deepEqual([book.holder, book.works, book.other_works], ['standby', true, false])
  // The holder says nothing about the other one.
  assert.equal(apply(book, {op: 'beat', host: 'standby'}, 132).book.other_works, false)
  assert.equal(apply(book, {op: 'beat', host: 'laptop', works: true}, 132).book.other_works, true)
  book = apply(book, {op: 'checkpoint'}, 133).book
  book = apply(book, {op: 'handback', host: 'laptop'}, 134).book
  assert.deepEqual([book.holder, book.works, book.other_works], ['laptop', true, true])
})

test('a standby that goes on after its last word takes that back', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop'}, 100).book
  book = apply(book, {op: 'claim', host: 'standby'}, 130).book
  book = apply(book, {op: 'checkpoint'}, 140).book
  book = apply(book, {op: 'claim', host: 'standby'}, 145).book
  assert.deepEqual([book.epoch, book.checkpoint], [2, false])
  assert.equal(apply(book, {op: 'handback', host: 'laptop'}, 146).ok, false)
})

test('a checkpoint counts once all of its parts are there, and only what is new is sent', async () => {
  const {ask, kept} = factory()
  const mine = {host: 'laptop', epoch: 1}
  await ask({op: 'beat', host: 'laptop'})
  const first = {head: '{"version":1}', 'jobs/fix': '{"id":"fix","at":1}', 'jobs/long': 'ü'.repeat(1_200_000)}
  const asked = await ask({op: 'save_checkpoint', ...mine, records: records(first)})
  assert.deepEqual([asked.stored, asked.missing.length], [false, 3])
  assert.deepEqual(await ask({op: 'load_checkpoint'}), {checkpoint: null})
  assert.match((await ask({op: 'put_parts', ...mine, parts: {[hash('a')]: 'b'}})).error, /hash/)
  await ask({op: 'put_parts', ...mine, parts: parts(first)})
  assert.deepEqual(await ask({op: 'save_checkpoint', ...mine, records: records(first)}), {stored: true})

  const second = {...first, 'jobs/fix': '{"id":"fix","at":2}'}
  assert.deepEqual((await ask({op: 'save_checkpoint', ...mine, records: records(second)})).missing, [hash(second['jobs/fix'])])
  assert.deepEqual((await ask({op: 'load_checkpoint'})).checkpoint, {...mine, records: records(first)})
  await ask({op: 'put_parts', ...mine, parts: {[hash(second['jobs/fix'])]: second['jobs/fix']}})
  await ask({op: 'save_checkpoint', ...mine, records: records(second)})
  const {checkpoint} = await ask({op: 'load_checkpoint'})
  const back = await ask({op: 'get_parts', hashes: Object.values(checkpoint.records)})
  assert.deepEqual(back.parts, parts(second))
  assert.equal([...kept().keys()].some(key => key.startsWith('part:' + hash(first['jobs/fix']))), false)
})

test('a checkpoint takes no vault, and only from the computer that has the lease', async () => {
  const {ask} = factory()
  await ask({op: 'beat', host: 'laptop'})
  const some = {head: '{}', 'vault/key': 'no'}
  const vault = await ask({op: 'save_checkpoint', host: 'laptop', epoch: 1, records: records(some)})
  assert.deepEqual(vault, {error: 'refused', key: 'vault/key'})
  for (const other of [{host: 'standby', epoch: 1}, {host: 'laptop', epoch: 2}, {}]) {
    for (const op of ['save_checkpoint', 'put_parts']) {
      assert.equal((await ask({op, ...other, records: records({head: '{}'}), parts: {}})).error, 'this host does not hold the lease')
    }
  }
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
