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

test('each role belongs to one computer, until that is quiet', () => {
  const says = (book, op, host, computer, at) => apply(book, {op, host, computer}, at)
  let book = says(empty(), 'beat', 'laptop', 'old', 100).book
  for (const op of ['status', 'beat', 'claim']) {
    assert.equal(says(book, op, 'laptop', 'new', 124).error, 'another computer has this role', op)
  }
  book = says(book, 'beat', 'standby', 'mini', 125).book
  assert.equal(says(book, 'beat', 'standby', 'studio', 126).error, 'another computer has this role')

  // The mini takes over. Then it is gone too, and the studio goes on from what it left.
  book = says(book, 'claim', 'standby', 'mini', 126).book
  assert.deepEqual([book.holder, book.epoch], ['standby', 2])
  assert.equal(says(book, 'status', 'standby', 'studio', 150).ok, false)
  book = says(book, 'beat', 'standby', 'studio', 151).book
  assert.deepEqual([book.holder, book.epoch, book.last_beat], ['standby', 3, 151])
  assert.equal(says(book, 'beat', 'standby', 'mini', 152).ok, false, 'now that one waits')
  assert.equal(says(book, 'beat', 'standby', 'studio', 156).book.epoch, 3)
})

test('a computer that does not say which one it is goes on as before', () => {
  let book = apply(empty(), {op: 'beat', host: 'laptop', computer: 'one'}, 100).book
  book = apply(book, {op: 'beat', host: 'laptop'}, 101).book
  assert.deepEqual([book.epoch, book.last_beat], [1, 101])
  // Nor does a lease that kept its book before there were such names.
  const {computers, ...older} = book
  assert.deepEqual(computers, {laptop: {id: 'one', at: 100}})
  book = apply(older, {op: 'beat', host: 'laptop', computer: 'one'}, 102).book
  assert.deepEqual([book.epoch, book.last_beat], [1, 102])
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
  return {ask, kept: () => storages.get('one').kept, storage: () => storages.get('one')}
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
  await ask({op: 'save_checkpoint', ...mine, computer: 'one', records: records(second)})
  assert.equal((await ask({op: 'load_checkpoint'})).checkpoint.computer, 'one')
  assert.equal([...kept().keys()].some(key => key.startsWith('part:' + hash(first['jobs/fix']))), false)
})

/** So many finished jobs. The last one is worked on, so its part is another one each time. */
function finished(jobs, now) {
  const texts = {head: `head ${now}`}
  for (let n = 0; n < jobs; n++) {
    texts[`jobs/spool-src-${n}-abcdef`] = `job ${n} ${n + 1 === jobs ? now : 'done'}`
    texts[`runs/q-spool-src-${n}-abcdef`] = `run ${n}`
  }
  return texts
}

test('a checkpoint of many thousand jobs is kept, and so is the one after it', async () => {
  const {ask, kept} = factory()
  const mine = {host: 'laptop', epoch: 1}
  await ask({op: 'beat', host: 'laptop'})
  // The names of these jobs, and the list of their parts, are both longer than a value may be.
  for (const [jobs, now] of [[1, 'first'], [15_000, 'second'], [2, 'third']]) {
    const all = finished(jobs, now)
    await ask({op: 'put_parts', ...mine, parts: parts(all)})
    assert.deepEqual(await ask({op: 'save_checkpoint', ...mine, records: records(all)}), {stored: true})
    const {checkpoint} = await ask({op: 'load_checkpoint'})
    assert.deepEqual(checkpoint, {...mine, records: records(all)})
    assert.deepEqual((await ask({op: 'get_parts', hashes: Object.values(checkpoint.records)})).parts, parts(all))
  }
  const pieces = [...kept().keys()].filter(key => key.startsWith('part:'))
  assert.equal(pieces.length, 5, 'what no checkpoint needs any more is gone')
})

test('a checkpoint that cannot be kept is an error, and the last one stays', async () => {
  const {ask, storage} = factory()
  const mine = {host: 'laptop', epoch: 1}
  await ask({op: 'beat', host: 'laptop'})
  const [first, second] = ['first', 'second'].map(now => finished(3, now))
  await ask({op: 'put_parts', ...mine, parts: parts(first)})
  await ask({op: 'save_checkpoint', ...mine, records: records(first)})
  const {put} = storage()
  // Each write of the second one fails once, and it is tried again.
  for (let fails = 0, done = false; !done; fails++) {
    let writes = 0
    storage().put = async (...value) => {
      if (writes++ === fails) throw new Error('no room')
      return put(...value)
    }
    const said = [
      await ask({op: 'put_parts', ...mine, parts: parts(second)}),
      await ask({op: 'save_checkpoint', ...mine, records: records(second)}),
    ]
    done = writes <= fails
    assert.equal(said.some(({error}) => /could not keep or read/.test(error)), !done, JSON.stringify(said))
    const {checkpoint} = await ask({op: 'load_checkpoint'})
    const back = await ask({op: 'get_parts', hashes: Object.values(checkpoint.records)})
    const whole = [first, second].some(all => JSON.stringify(checkpoint.records) === JSON.stringify(records(all)))
    assert.ok(whole, 'one of the two, and not half of each')
    assert.deepEqual(Object.keys(back.parts).sort(), [...new Set(Object.values(checkpoint.records))].sort())
    assert.ok(Object.entries(back.parts).every(([sum, text]) => hash(text) === sum))
  }
  assert.deepEqual((await ask({op: 'load_checkpoint'})).checkpoint.records, records(second))
})

test('a checkpoint from before the names were in pieces is still read, and the next one goes on from it', async () => {
  const {ask, kept} = factory()
  const mine = {host: 'laptop', epoch: 1}
  await ask({op: 'beat', host: 'laptop'})
  const first = {head: 'head 1', 'jobs/one': 'job one', 'jobs/two': 'job two'}
  kept().set('checkpoint', {...mine, records: records(first)})
  kept().set('parts', Object.fromEntries(Object.keys(parts(first)).map(sum => [sum, 1])))
  for (const [sum, text] of Object.entries(parts(first))) kept().set(`part:${sum}:0`, text)
  assert.deepEqual((await ask({op: 'load_checkpoint'})).checkpoint, {...mine, records: records(first)})
  assert.deepEqual((await ask({op: 'get_parts', hashes: Object.values(records(first))})).parts, parts(first))

  const second = {...first, 'jobs/two': 'job two is done'}
  const asked = await ask({op: 'save_checkpoint', ...mine, records: records(second)})
  assert.deepEqual(asked.missing, [hash(second['jobs/two'])], 'only what is new is sent')
  await ask({op: 'put_parts', ...mine, parts: {[hash(second['jobs/two'])]: second['jobs/two']}})
  assert.deepEqual(await ask({op: 'save_checkpoint', ...mine, records: records(second)}), {stored: true})
  const {checkpoint} = await ask({op: 'load_checkpoint'})
  assert.deepEqual((await ask({op: 'get_parts', hashes: Object.values(checkpoint.records)})).parts, parts(second))
})

test('what a factory kept is all gone once that is asked for, and it begins anew', async () => {
  const {ask, kept} = factory()
  const mine = {host: 'laptop', epoch: 1}, all = finished(2, 'now')
  await ask({op: 'beat', host: 'laptop'})
  await ask({op: 'put_parts', ...mine, parts: parts(all)})
  await ask({op: 'save_checkpoint', ...mine, records: records(all)})
  assert.deepEqual(await ask({op: 'forget'}, 'wrong'), {error: 'signed_out'})
  assert.ok(kept().size > 0)
  assert.deepEqual(await ask({op: 'forget'}), {forgotten: true})
  assert.equal(kept().size, 0)
  assert.deepEqual(await ask({op: 'load_checkpoint'}), {checkpoint: null})
  assert.equal((await ask({op: 'beat', host: 'standby'})).holder, 'standby')
})

test('one factory has room for 200 MB, and what is no longer needed makes room again', async () => {
  const {ask, kept} = factory()
  const mine = {host: 'laptop', epoch: 1}
  await ask({op: 'beat', host: 'laptop'})
  const first = {head: 'head 1', 'jobs/large': 'l'.repeat(1000), 'jobs/older': 'from an older lease'}
  await ask({op: 'put_parts', ...mine, parts: parts(first)})
  await ask({op: 'save_checkpoint', ...mine, records: records(first)})
  // As if that one text were so large that 100 bytes are left besides the one that nobody counted yet.
  const [head, large, older] = Object.values(records(first))
  kept().set('parts', {[head]: [1, 6], [large]: [1, 200_000_000 - 125], [older]: 1})
  const second = {head: 'ü'.repeat(51), 'jobs/older': first['jobs/older']}
  const full = await ask({op: 'put_parts', ...mine, parts: parts(second)})
  assert.match(full.error, /^the cloud lease keeps up to 200 MB of one factory/)
  assert.deepEqual((await ask({op: 'load_checkpoint'})).checkpoint.records, records(first))
  assert.deepEqual((await ask({op: 'save_checkpoint', ...mine, records: records(second)})).missing, [hash(second.head)])

  const less = {...second, head: 'ü'.repeat(50)}
  assert.deepEqual(await ask({op: 'put_parts', ...mine, parts: parts(less)}), {kept: 2})
  // The same texts once more need no more room.
  assert.deepEqual(await ask({op: 'put_parts', ...mine, parts: parts(less)}), {kept: 2})
  assert.deepEqual(await ask({op: 'save_checkpoint', ...mine, records: records(less)}), {stored: true})
  assert.deepEqual(await ask({op: 'put_parts', ...mine, parts: parts(second)}), {kept: 2})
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
