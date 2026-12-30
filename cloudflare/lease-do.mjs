/** One writer lease per factory. A second holder is refused. */
import {DurableObject} from 'cloudflare:workers'
import {apply, empty} from './lease.mjs'

export class Lease extends DurableObject {
  async fetch(request) {
    let body
    try {
      body = await request.json()
    } catch {
      return Response.json({error: 'body'}, {status: 400})
    }
    const book = (await this.ctx.storage.get('book')) ?? empty()
    const at = Number.isInteger(body.at) ? body.at : Math.floor(Date.now() / 1000)
    const result = apply(book, body, at)
    if (result.ok) await this.ctx.storage.put('book', result.book)
    return Response.json(result.ok ? result.book : {error: result.error}, {status: result.status})
  }
}
