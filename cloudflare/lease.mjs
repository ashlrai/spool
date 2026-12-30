/** Lease rules shared by the Durable Object and the tests. Times are seconds. */
export const BLIP = 15
export const OFFLINE = 25

const hosts = new Set(['laptop', 'standby'])

export function empty() {
  return {epoch: 1, holder: 'laptop', last_beat: 0, checkpoint: false, started: []}
}

function refuse(error, status = 409) {
  return {ok: false, status, error}
}

function hostOk(host) {
  return hosts.has(host)
}

export function apply(book, action, at) {
  const next = {
    epoch: book.epoch,
    holder: book.holder,
    last_beat: book.last_beat,
    checkpoint: book.checkpoint,
    started: [...book.started],
  }
  const quiet = Math.max(0, at - next.last_beat)
  if (action.op === 'status') return {ok: true, status: 200, book: next}
  if (!hostOk(action.host) && action.op !== 'checkpoint') return refuse('host is laptop or standby', 400)

  if (action.op === 'beat') {
    if (next.holder === action.host || next.last_beat === 0) {
      next.holder = action.host
      next.last_beat = at
    }
    return {ok: true, status: 200, book: next}
  }

  if (action.op === 'claim') {
    if (action.host !== 'standby') return refuse('only the standby claims a quiet lease')
    if (quiet < OFFLINE || quiet < BLIP) return refuse('the holder is not offline')
    if (next.holder !== 'standby') {
      next.epoch += 1
      next.holder = 'standby'
      next.checkpoint = false
      next.started = []
    }
    next.last_beat = at
    return {ok: true, status: 200, book: next}
  }

  if (action.op === 'dispatch') {
    const job = action.job
    if (typeof job !== 'string' || !job || job.length > 80) return refuse('job id', 400)
    if (action.epoch !== next.epoch) return refuse('stale epoch cannot dispatch')
    if (next.holder !== action.host) return refuse('this host does not hold the lease')
    if (next.started.includes(job)) return refuse('the same job is not started twice for one epoch')
    next.started.push(job)
    return {ok: true, status: 200, book: next}
  }

  if (action.op === 'checkpoint') {
    if (next.holder !== 'standby') return refuse('only the standby confirms a checkpoint')
    next.checkpoint = true
    return {ok: true, status: 200, book: next}
  }

  if (action.op === 'handback') {
    if (action.host !== 'laptop') return refuse('only the laptop takes the lease back')
    if (!next.checkpoint) return refuse('handback waits for a confirmed checkpoint')
    next.epoch += 1
    next.holder = 'laptop'
    next.checkpoint = false
    next.started = []
    next.last_beat = at
    return {ok: true, status: 200, book: next}
  }

  return refuse('unknown action', 400)
}
