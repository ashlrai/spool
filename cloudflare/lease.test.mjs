import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {register} from 'node:module'
import {accept} from './checkpoint.mjs'
import {apply, empty} from './lease.mjs'

// The lease as it is deployed, on a stand-in for the one thing that only Cloudflare has.
register('data:text/javascript,' + encodeURIComponent(`
  const url = 'data:text/javascript,export class DurableObject { constructor(ctx, env) { this.ctx = ctx; this.env = env } }'
  export const resolve = (name, context, next) => name === 'cloudflare:workers' ? {url, shortCircuit: true} : next(name, context)
`))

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

test('a job of the checkpoint is left for the standby that runs it', async t => {
  const {default: worker, Lease} = await import('./worker.mjs')
  const kept = new Map()
  const storage = {
    get: async key => structuredClone(kept.get(key)),
    put: async (key, value) => void kept.set(key, structuredClone(value)),
    getAlarm: async () => kept.get('alarm') ?? null,
    setAlarm: async at => void kept.set('alarm', at),
  }
  const lease = new Lease({storage}, {})
  const env = {SPOOL_LEASE_TOKEN: 'secret', LEASE: {idFromName: name => name, get: () => lease}}
  const ask = async body => (await worker.fetch(new Request('https://lease.invalid/lease/one', {
    method: 'POST', headers: {authorization: 'Bearer secret'}, body: JSON.stringify(body),
  }), env)).json()

  t.mock.timers.enable({apis: ['Date'], now: 1_000_000})
  await ask({op: 'save_checkpoint', checkpoint: {factory_id: 'one', queue: [{id: 'fix', status: 'queued'}]}})
  await ask({op: 'beat', host: 'laptop'})
  for (let round = 0; round < 6; round++) {
    t.mock.timers.tick(5000)
    await lease.alarm()
  }
  const book = await ask({op: 'status'})
  assert.deepEqual([book.holder, book.epoch, book.started, book.checkpoint], ['standby', 2, [], false])
  const mine = await ask({op: 'dispatch', host: 'standby', epoch: 2, job: 'fix'})
  assert.deepEqual(mine.started, ['fix'])
})

test('a checkpoint keeps the queue and refuses the vault', () => {
  const kept = accept({factory_id: 'one', queue: [{id: 'fix', status: 'queued'}]})
  assert.equal(kept.ok, true)
  const refused = accept({factory_id: 'one', vault: {key: 'no'}})
  assert.equal(refused.ok, false)
  assert.equal(refused.key, 'vault')
})

test('a checkpoint the Mac exports is kept', () => {
  const src = readFileSync(new URL('../src/peer/checkpoint.rs', import.meta.url), 'utf8')
  const block = src.match(/pub struct Checkpoint \{([\s\S]*?)\n\}/)
  assert.ok(block)
  const fields = [...block[1].matchAll(/^\s*pub (\w+):/gm)].map((match) => match[1])
  assert.ok(fields.includes('made_at'))
  assert.ok(fields.includes('common'))
  const body = Object.fromEntries(
    fields.map((field) => [field, field === 'version' || field === 'made_at' ? 1 : []]),
  )
  const kept = accept(body)
  assert.equal(kept.ok, true, kept.key)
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
