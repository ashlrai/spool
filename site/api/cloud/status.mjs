import {json, route} from './device.mjs'
import {leaseOf, ownedFactory} from './state.mjs'

const revertWindow = 7 * 86_400
const stallSeconds = 300
const finished = new Set(['done', 'verified'])
const seconds = value => Number.isSafeInteger(value) && value >= 0
const validId = value => Number.isSafeInteger(value) || (typeof value === 'string' && value.trim())
const leadStages = ['opened_at', 'merged_at', 'released_at', 'installed_at']
const leadSpans = [
  ['open_to_merge', 'opened_at', 'merged_at'],
  ['merge_to_release', 'merged_at', 'released_at'],
  ['release_to_install', 'released_at', 'installed_at'],
  ['open_to_install', 'opened_at', 'installed_at'],
]

function byId(a, b) {
  if (typeof a === 'number' && typeof b === 'number') return a - b
  if (typeof a === 'number') return -1
  if (typeof b === 'number') return 1
  return a < b ? -1 : a > b ? 1 : 0
}

function outcomes(receipts) {
  const counts = {verified: 0, waiting: 0, reverted: 0, ignored: 0, charged: false}
  if (!Array.isArray(receipts)) return counts

  const now = Math.floor(Date.now() / 1000)
  const seen = new Set()
  for (const receipt of receipts) {
    const {type, id, merged_at, checks_passed, reverted_at = null} = receipt ?? {}
    if (type !== 'pull_request' || !validId(id) || typeof checks_passed !== 'boolean' ||
        (merged_at !== null && !seconds(merged_at)) ||
        (reverted_at !== null && (!seconds(reverted_at) || merged_at === null || reverted_at < merged_at))) {
      counts.ignored++
      continue
    }
    if (!checks_passed || merged_at === null || merged_at > now || seen.has(id)) continue
    seen.add(id)

    const deadline = merged_at + revertWindow
    if (reverted_at !== null && reverted_at <= now && reverted_at <= deadline) counts.reverted++
    else if (now <= deadline) counts.waiting++
    else counts.verified++
  }
  return counts
}

function measure(durations) {
  durations.sort((a, b) => a - b)
  const middle = durations.length >> 1
  return {
    count: durations.length,
    median_seconds: durations.length
      ? durations.length % 2 ? durations[middle] : Math.ceil((durations[middle - 1] + durations[middle]) / 2)
      : null,
    max_seconds: durations.length ? durations[durations.length - 1] : null,
  }
}

function leadTime(receipts) {
  const durations = Object.fromEntries(leadSpans.map(([name]) => [name, []]))
  const report = {ignored: 0, reverted: 0}
  if (Array.isArray(receipts)) {
    const now = Math.floor(Date.now() / 1000)
    const seen = new Set()
    for (const receipt of receipts) {
      const {type, id, checks_passed, reverted_at = null} = receipt ?? {}
      const times = {}
      for (const stage of leadStages) times[stage] = receipt?.[stage] ?? null
      // A stage may be absent; each present stage answers to the nearest earlier one present.
      let previous = null, ordered = true
      for (const stage of leadStages) {
        const at = times[stage]
        if (at === null) continue
        if (previous !== null && at < previous) ordered = false
        previous = at
      }
      const merged_at = times.merged_at
      if (type !== 'pull_request' || !validId(id) || typeof checks_passed !== 'boolean' ||
          leadStages.some(stage => times[stage] !== null && !seconds(times[stage])) ||
          (reverted_at !== null && !seconds(reverted_at)) ||
          merged_at === null || merged_at > now || !ordered ||
          (reverted_at !== null && reverted_at < merged_at)) {
        report.ignored++
        continue
      }
      if (!checks_passed || seen.has(id)) continue
      seen.add(id)
      if (reverted_at !== null && reverted_at <= now) {
        report.reverted++
        continue
      }
      for (const [name, start, end] of leadSpans) {
        if (times[start] !== null && times[end] !== null) durations[name].push(times[end] - times[start])
      }
    }
  }
  for (const [name] of leadSpans) report[name] = measure(durations[name])
  return report
}

// Finishing order on a job graph without recursion: a chain can be longer than a call stack.
function walk(graph, root, seen, order) {
  seen.add(root)
  const stack = [[root, graph.get(root).values()]]
  while (stack.length) {
    const [node, edges] = stack[stack.length - 1]
    let next = edges.next()
    while (!next.done && seen.has(next.value)) next = edges.next()
    if (next.done) {
      stack.pop()
      order?.push(node)
    } else {
      seen.add(next.value)
      stack.push([next.value, graph.get(next.value).values()])
    }
  }
}

function indexJobs(jobs) {
  const index = new Map()
  for (const job of jobs) {
    const {id, status, depends_on: needs = []} = job ?? {}
    const valid = job !== null && typeof job === 'object' && !Array.isArray(job) &&
      validId(id) && typeof status === 'string' && status.trim() &&
      Array.isArray(needs) && needs.every(validId) && !index.has(id)
    if (valid) index.set(id, job)
  }
  return index
}

function progress(jobs, ignored) {
  const report = {stalled: [], cycles: [], blocked: [], ignored}
  const now = Math.floor(Date.now() / 1000)
  const open = new Map()
  for (const job of jobs.values()) {
    const {id, status, depends_on: needs = []} = job
    if (!finished.has(status)) open.set(id, new Set(needs))
    if (status !== 'running') continue
    // A heartbeat is a sign of life, never of progress.
    const times = [job.started_at, job.last_progress_at, job.checkpoint_at]
      .filter(at => seconds(at) && at <= now)
    if (!times.length) continue
    const idle = now - Math.max(...times)
    if (idle >= stallSeconds) report.stalled.push({id, idle_seconds: idle})
  }
  report.stalled.sort((a, b) => b.idle_seconds - a.idle_seconds || byId(a.id, b.id))

  // A depends_on edge only counts between unfinished jobs; done and verified never block.
  const dependents = new Map([...open.keys()].map(id => [id, []]))
  for (const needs of open.values()) for (const dep of [...needs]) if (!open.has(dep)) needs.delete(dep)
  for (const [id, needs] of open) for (const dep of needs) dependents.get(dep).push(id)

  // Kosaraju: finishing order on the dependent edges, then components on depends_on.
  const order = [], passed = new Set()
  for (const id of open.keys()) if (!passed.has(id)) walk(dependents, id, passed, order)
  passed.clear()
  const cyclic = new Set()
  for (const id of order.reverse()) {
    if (passed.has(id)) continue
    const group = []
    walk(open, id, passed, group)
    if (group.length > 1 || open.get(group[0]).has(group[0])) {
      for (const member of group) cyclic.add(member)
    }
  }

  // So are the jobs waiting on a cycle, directly or through other unfinished jobs.
  const cycled = new Set(cyclic), queue = [...cyclic]
  while (queue.length) {
    for (const other of dependents.get(queue.shift())) {
      if (!cycled.has(other)) {
        cycled.add(other)
        queue.push(other)
      }
    }
  }
  report.cycles = [...cycled].sort(byId)

  for (const [id, needs] of open) {
    const blocking = [...needs].filter(dep => jobs.get(dep).status === 'failed').sort(byId)
    if (blocking.length) report.blocked.push({id, failed: blocking})
  }
  report.blocked.sort((a, b) => byId(a.id, b.id))
  return report
}

function readyJobs(jobs) {
  const dependents = new Map([...jobs.keys()].map(id => [id, []]))
  for (const {id, depends_on = []} of jobs.values()) {
    for (const dep of depends_on) dependents.get(dep)?.push(id)
  }

  // Walk from each ready or failed job once, so converging paths count only once.
  const ready = [], failures = new Map()
  for (const {id, status, depends_on = []} of jobs.values()) {
    const runnable = status === 'queued' && depends_on.every(dep => finished.has(jobs.get(dep)?.status))
    if (!runnable && status !== 'failed' && status !== 'canceled') continue
    const reached = new Set()
    walk(dependents, id, reached)
    reached.delete(id)
    if (runnable) {
      // Even a finished dependency can point back to this job.
      if (depends_on.some(dep => reached.has(dep))) continue
      const unlocks = [...reached].filter(other => !finished.has(jobs.get(other).status)).length
      ready.push({id, unlocks})
    } else {
      for (const other of reached) {
        if (jobs.get(other).status !== 'queued') continue
        if (!failures.has(other)) failures.set(other, [])
        failures.get(other).push(id)
      }
    }
  }
  ready.sort((a, b) => b.unlocks - a.unlocks || byId(a.id, b.id))
  const failed_dependencies = [...failures].map(([id, failed]) => ({id, failed: failed.sort(byId)}))
  failed_dependencies.sort((a, b) => byId(a.id, b.id))
  return {ready: ready.slice(0, 20), failed_dependencies}
}

export const GET = route('GET', async ({user: {user_id, login, name}, store, query}) => {
  const factory_id = query.get('factory_id')
  const factory = await ownedFactory(store, user_id, factory_id)
  if (factory_id !== null && factory?.factory_id !== factory_id) return json({error: 'unlinked'}, 400)
  const [held, lease, checkpoint, entitlement] = await Promise.all([
    factory && leaseOf(factory.factory_id),
    factory && store.lease(user_id, factory.factory_id),
    factory && store.checkpointOf(user_id, factory.factory_id),
    store.entitlement(user_id),
  ])
  const body = checkpoint ? JSON.parse(checkpoint.body) : null
  const jobs = Array.isArray(body?.jobs) ? body.jobs : []
  const index = indexJobs(jobs)
  const report = {
    user: {id: user_id, login, name},
    entitlement: {
      plan: entitlement?.plan ?? '', status: entitlement?.status ?? 'none',
      until: Number(entitlement?.until_at ?? 0), interval: entitlement?.interval ?? '',
    },
    link: factory ? {factory_id: factory.factory_id} : null,
    lease: held ?? (lease ? {holder: lease.holder, epoch: Number(lease.epoch)} : null),
    outcomes: outcomes(body?.receipts),
    progress: progress(index, jobs.length - index.size),
  }
  if (query.get('ready') === '1') Object.assign(report, readyJobs(index))
  if (query.get('lead_time') !== null) report.lead_time = leadTime(body?.receipts)
  return json(report)
})
