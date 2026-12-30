import {planById} from '../../lib/pricing.mjs'
// The billing view of a plan omits hosted_factory.
import pricing from '../../pricing.json' with {type: 'json'}
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

const meters = ['hosted_factory_hour', 'agent_run', 'compute_minute', 'verified_outcome']
const count = value => Number.isSafeInteger(value) && value >= 0

// The documented default monthly overage cap in cents. An Enterprise contract sets its own.
function spendCap(plan) {
  if (plan.id === 'enterprise') return null
  const seats = plan.per_seat ? plan.min_seats : 1
  return (plan.id === 'payg' ? 50 : 100) * seats * 100
}

// The same allowance, seat and rate rules as GET /api/billing/usage: no subscription
// fee, and no outcome charge while outcome billing is off. Null marks unusable usage.
function overageCents(plan, totals) {
  const seats = plan.per_seat ? plan.min_seats : 1
  if (!count(seats) || !seats) return null
  const rates = plan.id === 'payg' ? pricing.payg_usd : pricing.overage_usd
  let overage = 0
  for (const meter of meters) {
    const used = totals[meter] ?? 0
    const allowance = meter === 'verified_outcome' ? null : plan.included?.[meter + 's']
    if (!count(used) || (allowance !== null && !count(allowance))) return null
    const included = allowance === null ? null : allowance * seats
    const extra = included === null ? 0 : Math.max(0, used - included)
    const rate = extra && plan.billing?.usage !== false ? rates?.[meter] : 0
    if (!Number.isFinite(rate) || rate < 0) return null
    overage += extra * rate * 100
  }
  return Math.round(overage)
}

function withinGrace(untilAt) {
  const until = Number(untilAt)
  const grace = Number(process.env.SPOOL_PAST_DUE_GRACE_SECONDS ?? 259200)
  if (!Number.isSafeInteger(grace) || grace < 0) return false
  return until > 0 && until > Math.floor(Date.now() / 1000) - grace
}

// A plan's limit on jobs running at once. A SPOOL_PRICING that parses and names the
// plan sets it; anything else keeps the bundled one. Only a whole number from 0
// limits: the bundled null means as many as the factory can hold.
function jobLimit(plan) {
  let plans = null
  try { plans = JSON.parse(process.env.SPOOL_PRICING)?.plans } catch { /* The bundle stands. */ }
  const given = Array.isArray(plans) ? plans.find(row => row?.id === plan.id) : null
  const limit = (given ?? plan).included?.concurrent_jobs
  return count(limit) ? limit : null
}

/** The jobs marked running in the checkpoints of the customer's other factories. */
async function runningJobs(store, user_id, except) {
  let running = 0
  for (const {factory_id} of await store.factories(user_id)) {
    if (factory_id === except) continue
    let body = (await store.checkpointOf(user_id, factory_id))?.body
    if (typeof body === 'string') {
      try { body = JSON.parse(body) } catch { body = null }
    }
    if (Array.isArray(body?.jobs)) running += body.jobs.filter(job => job?.status === 'running').length
  }
  return running
}

export const POST = route('POST', async ({user: {user_id}, store, body: {factory_id, epoch}}) => {
  if (!factory_id || !Number.isInteger(epoch)) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)

  const {plan, status, until_at} = await store.entitlement(user_id) ?? {}
  const billed = planById(pricing, plan)
  if (billed?.hosted_factory !== true || !['active', 'trialing', 'past_due'].includes(status)) {
    return json({error: 'factory_not_entitled'}, 403)
  }
  if (status === 'past_due' && !withinGrace(until_at)) return json({error: 'past_due'}, 403)

  const period = new Date().toISOString().slice(0, 7)
  const cap = spendCap(billed)
  if (cap !== null) {
    const overage = overageCents(billed, await store.meterTotals(user_id, period))
    if (overage === null) return json({error: 'unavailable'}, 503)
    if (overage >= cap) return json({error: 'spend_cap_reached', cap_cents: cap, overage_cents: overage, period}, 403)
  }

  const limit = jobLimit(billed)
  if (limit !== null) {
    const running = await runningJobs(store, user_id, factory_id)
    if (running >= limit) return json({error: 'concurrency_limit', limit, running}, 403)
  }

  if (!await store.takeLease({user_id, factory_id, holder: user_id, epoch})) return json({error: 'stale_epoch'}, 409)
  return json({holder: user_id, epoch})
})
