/** One writer lease per factory, and the checkpoint of its holder. A second holder is refused. */
import {DurableObject} from 'cloudflare:workers'
import {get, load, put, save} from './checkpoint.mjs'
import {apply, empty} from './lease.mjs'

/** Only whoever holds the lease may write these. */
const writes = {put_parts: put, save_checkpoint: save}
const reads = {load_checkpoint: load, get_parts: get}

/** The factory is linked no more, so nothing of it stays. */
async function forget(storage) {
  await storage.deleteAll()
  return {status: 200, body: {forgotten: true}}
}

export class Lease extends DurableObject {
  async fetch(request) {
    let body
    try {
      body = await request.json()
    } catch {
      return Response.json({error: 'body'}, {status: 400})
    }
    const {storage} = this.ctx
    const book = await storage.get('book') ?? empty()
    if (Object.hasOwn(writes, body.op) && (body.host !== book.holder || body.epoch !== book.epoch)) {
      return Response.json({error: 'this host does not hold the lease'}, {status: 409})
    }
    const step = writes[body.op] ?? reads[body.op] ?? (body.op === 'forget' ? forget : null)
    if (step) {
      try {
        const done = await step(storage, body)
        return Response.json(done.body, {status: done.status})
      } catch (error) {
        console.error(`${body.op}:`, error)
        return Response.json({error: 'the cloud lease could not keep or read the checkpoint'}, {status: 500})
      }
    }
    const at = Number.isInteger(body.at) ? body.at : Math.floor(Date.now() / 1000)
    const result = apply(book, body, at)
    if (result.ok) await storage.put('book', result.book)
    // Each computer has its own clock, so it goes by this one to tell how long ago something was.
    return Response.json(result.ok ? {...result.book, at} : {error: result.error}, {status: result.status})
  }

  /** An older lease can have set one. The computers themselves say who is there and who takes over. */
  async alarm() {}
}
