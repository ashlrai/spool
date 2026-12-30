/** One turn of the hosted brain. It starts each queued job once while the standby holds the lease. */
import {apply} from './lease.mjs'

export function jobsOf(checkpoint) {
  const rows = checkpoint?.queue ?? checkpoint?.jobs ?? []
  const found = []
  for (const row of rows) {
    if (!row || typeof row !== 'object') continue
    const job = row.id
    const status = row.status ?? 'queued'
    if (typeof job === 'string' && job && (status === 'queued' || status === 'waiting' || status === 'ready')) {
      found.push(job)
    }
  }
  return found
}

export function turn(book, checkpoint, receipts, at) {
  let next = book
  const started = []
  const kept = {...receipts}
  if (next.holder !== 'standby') return {book: next, receipts: kept, started}
  for (const job of jobsOf(checkpoint)) {
    const dispatched = apply(next, {op: 'dispatch', host: 'standby', epoch: next.epoch, job}, at)
    if (!dispatched.ok) continue
    next = dispatched.book
    kept[job] = {job, ran: true, at}
    started.push(job)
  }
  if (started.length) {
    const confirmed = apply(next, {op: 'checkpoint'}, at)
    if (confirmed.ok) next = confirmed.book
  }
  return {book: next, receipts: kept, started}
}
