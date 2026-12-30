/** One writer lease per factory. A second holder is refused. */
import {DurableObject} from 'cloudflare:workers'
import {turn} from './brain.mjs'
import {accept} from './checkpoint.mjs'
import {apply, empty} from './lease.mjs'

export class Lease extends DurableObject {
  async fetch(request) {
    let body
    try {
      body = await request.json()
    } catch {
      return Response.json({error: 'body'}, {status: 400})
    }
    if (body.op === 'save_checkpoint') {
      const checked = accept(body.checkpoint)
      if (!checked.ok) return Response.json({error: checked.error, key: checked.key}, {status: checked.status})
      await this.ctx.storage.put('checkpoint', checked.body)
      return Response.json({stored: true})
    }
    if (body.op === 'load_checkpoint') {
      const checkpoint = (await this.ctx.storage.get('checkpoint')) ?? null
      return Response.json({checkpoint})
    }
    if (body.op === 'receipts') {
      const receipts = (await this.ctx.storage.get('receipts')) ?? {}
      return Response.json({receipts})
    }
    const book = (await this.ctx.storage.get('book')) ?? empty()
    const at = Number.isInteger(body.at) ? body.at : Math.floor(Date.now() / 1000)
    const result = apply(book, body, at)
    if (result.ok) await this.ctx.storage.put('book', result.book)
    const alarm = await this.ctx.storage.getAlarm()
    if (alarm == null) await this.ctx.storage.setAlarm(Date.now() + 5000)
    return Response.json(result.ok ? result.book : {error: result.error}, {status: result.status})
  }

  async alarm() {
    const book = (await this.ctx.storage.get('book')) ?? empty()
    const at = Math.floor(Date.now() / 1000)
    const quiet = at - book.last_beat
    let next = book
    if (book.holder === 'laptop' && book.last_beat > 0 && quiet >= 25) {
      const claimed = apply(book, {op: 'claim', host: 'standby'}, at)
      if (claimed.ok) next = claimed.book
    } else if (book.holder === 'standby') {
      const beat = apply(book, {op: 'beat', host: 'standby'}, at)
      if (beat.ok) next = beat.book
    }
    if (next.holder === 'standby') {
      const checkpoint = (await this.ctx.storage.get('checkpoint')) ?? null
      const receipts = (await this.ctx.storage.get('receipts')) ?? {}
      const ran = turn(next, checkpoint, receipts, at)
      next = ran.book
      if (ran.started.length) await this.ctx.storage.put('receipts', ran.receipts)
    }
    await this.ctx.storage.put('book', next)
    await this.ctx.storage.setAlarm(Date.now() + 5000)
  }
}
