/** Lease rules shared by the Durable Object and the tests. Times are seconds. */
export const OFFLINE = 25

const hosts = new Set(['laptop', 'standby'])

/** `other` is when the one without the lease last spoke. `works` is whether the holder is meant to,
 * and `other_works` the same of the other one. `computers` has the ID of the one in each role, and
 * when it last spoke. */
export function empty() {
  return {
    epoch: 1, holder: 'laptop', last_beat: 0, checkpoint: false, started: [], other: 0, works: true, other_works: true,
    computers: {},
  }
}

function refuse(error, status = 409) {
  return {ok: false, status, error}
}

function hostOk(host) {
  return hosts.has(host)
}

export function apply(book, action, at) {
  const next = {...empty(), ...book, started: [...book.started]}
  const quiet = Math.max(0, at - next.last_beat)
  // Two computers in one role would do the same jobs. An older program does not say which one it is.
  const id = hostOk(action.host) && typeof action.computer === 'string' ? action.computer.slice(0, 64) : null
  const last = id ? next.computers[action.host] : null
  const another = Boolean(last) && last.id !== id
  if (another && at - last.at < OFFLINE) return refuse('another computer has this role')
  if (action.op === 'status') return {ok: true, status: 200, book: next}
  if (!hostOk(action.host) && action.op !== 'checkpoint') return refuse('host is laptop or standby', 400)

  if (id && (action.op === 'beat' || action.op === 'claim')) {
    next.computers = {...next.computers, [action.host]: {id, at}}
    // It goes on from what the one before it left, and that one has to ask again.
    if (another && next.holder === action.host) {
      next.epoch += 1
      next.started = []
      next.checkpoint = false
    }
  }

  if (action.op === 'beat') {
    if (next.holder === action.host || next.last_beat === 0) {
      next.holder = action.host
      next.last_beat = at
      next.works = action.works !== false
    } else {
      next.other = at
      next.other_works = action.works !== false
    }
    return {ok: true, status: 200, book: next}
  }

  // Whoever holds the lease says with this that it works again, and that its last word is out of date.
  if (action.op === 'claim') {
    if (next.holder !== action.host) {
      if (quiet < OFFLINE) return refuse('the holder is not offline')
      if (action.host === 'standby' && !next.works) return refuse('somebody stopped the work on the laptop')
      next.epoch += 1
      next.holder = action.host
      next.started = []
      next.other = 0
      next.works = next.other_works = true
    }
    next.checkpoint = false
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
    next.other = at
    next.works = next.other_works = true
    return {ok: true, status: 200, book: next}
  }

  return refuse('unknown action', 400)
}
