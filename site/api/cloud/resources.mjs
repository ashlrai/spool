import {readFileSync} from 'node:fs'
import {readEntitlement} from '../../lib/account.mjs'
import {planById} from '../../lib/pricing.mjs'
// The billing view of a plan omits hosted_factory and failover.
import bundled from '../../pricing.json' with {type: 'json'}
import {signedIn} from './connect.mjs'
import {answered} from './device.mjs'
import {leaseOf} from './state.mjs'

const json = (body, status) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  },
})

const before = (a, b) => a < b ? -1 : a > b ? 1 : 0

function state(now, seen) {
  if (typeof seen !== 'number' || !Number.isFinite(seen)) return 'unknown'
  return now - seen <= 60 ? 'answered' : 'silent'
}

function row(grant, now) {
  const scope = String(grant.scope ?? '')
  const [kind, provider] = scope.includes('.') ? scope.split('.', 2) : ['plan', grant.provider ?? scope]
  const current = state(now, grant.last_seen)
  return {
    id: grant.grant_id ?? grant.id,
    name: grant.name ?? provider,
    kind: grant.kind ?? kind,
    provider: grant.provider ?? provider,
    state: current,
    answered: current === 'answered',
    remaining: grant.remaining ?? 'unknown',
    reset_at: grant.reset_at ?? grant.resets_at ?? null,
    job: grant.job ?? null,
  }
}

// The expiry-first rule of adapters/expiring_plan_allocation.py: spend what
// resets soonest, and never pick what cannot answer, is busy or is spent.
const kinds = {plan: 0, computer: 1}
const kindOrder = kind => kinds[kind] ?? 2

function choose(resources, now) {
  const recommended = [], unavailable = []
  for (const resource of resources) {
    let reason = null
    if (resource.state !== 'answered') reason = resource.state
    else if (resource.job !== null) reason = 'busy'
    else if (typeof resource.remaining === 'number' && resource.remaining <= 0) reason = 'exhausted'
    if (reason) unavailable.push({id: resource.id, reason})
    else recommended.push(resource)
  }
  const reset = row => Number.isFinite(row.reset_at) && row.reset_at > now ? row.reset_at : null
  recommended.sort((a, b) => {
    const ra = reset(a), rb = reset(b)
    return before(ra === null ? 1 : 0, rb === null ? 1 : 0) || before(ra, rb) ||
      before(kindOrder(a.kind), kindOrder(b.kind)) || before(a.kind, b.kind) ||
      before(String(a.id), String(b.id))
  })
  return {
    recommended: recommended.map(({id, kind, provider, reset_at}) => ({id, kind, provider, reset_at})),
    unavailable,
  }
}

// Full pricing, picked the way site/api/billing/usage.mjs picks it: a given value,
// the SPOOL_PRICING text, the SPOOL_PRICING_FILE file, then the bundled config.
function fullPricing({pricing, env = process.env, read = readFileSync} = {}) {
  if (pricing) return pricing
  if (typeof env.SPOOL_PRICING === 'string' && env.SPOOL_PRICING.trim()) {
    try { return JSON.parse(env.SPOOL_PRICING) } catch { /* The file or the bundle may still load. */ }
  }
  const named = env.SPOOL_PRICING_FILE
  if (typeof named === 'string' && named.trim()) {
    try { return JSON.parse(read(named, 'utf8')) } catch { /* The bundled config is the default. */ }
  }
  return bundled
}

/** A stored checkpoint must be a JSON object that names this factory, when it names one. */
function restorable(checkpoint, factoryId) {
  let body = checkpoint.body
  if (typeof body === 'string') {
    try { body = JSON.parse(body) } catch { return false }
  }
  return body !== null && typeof body === 'object' && !Array.isArray(body) &&
    (body.factory_id === undefined || body.factory_id === factoryId)
}

/** What keeps a hosted factory from being restored; the reasons adapters/failover_readiness_report.py names. */
function failover(plan, status, held, lease, checkpoint, factoryId) {
  if (plan?.hosted_factory !== true || plan.failover !== true) {
    return {ready: false, reasons: ['plan_without_failover']}
  }
  const reasons = []
  if (status !== 'active' && status !== 'trialing') reasons.push('entitlement_inactive')
  if (!lease) reasons.push('lease_missing')
  // The lease keeps the checkpoint of a computer that works, and does not say here whether it has one.
  if (checkpoint == null) reasons.push(held ? 'checkpoint_unknown' : 'checkpoint_missing')
  else if (!restorable(checkpoint, factoryId)) reasons.push('checkpoint_invalid')
  return {ready: !reasons.length, reasons}
}

async function factory(store, userId, row, plan, status) {
  const [held, stored, checkpoint] = await Promise.all([
    leaseOf(row.factory_id),
    store.lease(userId, row.factory_id),
    store.checkpointOf(userId, row.factory_id),
  ])
  const lease = held ?? stored
  return {
    factory_id: row.factory_id,
    lease_epoch: lease ? Number(lease.epoch) : null,
    has_checkpoint: checkpoint != null || (held ? null : false),
    failover: failover(plan, status, held, lease, checkpoint, row.factory_id),
  }
}

export function handler(options = {}) {
  return request => answered(async () => {
    if (request.method !== 'GET') return json({error: 'Method not allowed'}, 405)
    const {store, user} = await signedIn(request)
    if (!user) return json({error: 'signed_out'}, 401)
    const params = new URL(request.url).searchParams
    const ids = params.getAll('factory_id')
    if (ids.length > 1 || (ids.length === 1 && !ids[0].trim())) {
      return json({error: 'invalid_factory'}, 400)
    }
    const only = ids[0]?.trim()
    const pricing = fullPricing(options)
    const [grants, factories, entitlement] = await Promise.all([
      store.grants(user.user_id),
      store.factories(user.user_id),
      readEntitlement(store, user.user_id, pricing),
    ])
    const now = Date.now() / 1000
    const resources = grants.map(grant => row(grant, now))
      .sort((a, b) => before(a.kind, b.kind) || before(a.name, b.name) || before(String(a.id), String(b.id)))
    const plan = planById(pricing, entitlement.planId)
    let wanted = factories
    if (only) {
      const found = factories.find(row => row.factory_id === only)
      if (!found) return json({error: 'unlinked'}, 404)
      wanted = [found]
    }
    const linked = await Promise.all(wanted.map(row => factory(store, user.user_id, row, plan, entitlement.status)))
    if (params.get('readiness') === '1') {
      linked.sort((a, b) => (a.failover.ready - b.failover.ready) || before(a.factory_id, b.factory_id))
    }
    const body = {resources, factories: linked}
    if (params.get('choose') === '1') body.choice = choose(resources, now)
    return json(body, 200)
  })
}

export const GET = handler()
