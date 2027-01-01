import {seatsOf, withinGrace} from '../../lib/account.mjs'
import {planById} from '../../lib/pricing.mjs'
import {reached, spendCap} from '../../lib/spend.mjs'
// The billing view of a plan omits hosted_factory.
import pricing from '../../pricing.json' with {type: 'json'}
import {json, route} from './device.mjs'

const meters = ['hosted_factory_hour', 'agent_run', 'compute_minute', 'verified_outcome']
const count = value => Number.isSafeInteger(value) && value >= 0

// The same allowance, seat and rate rules as GET /api/billing/usage: no subscription
// fee, and no outcome charge while outcome billing is off. Null marks unusable usage.
function spent(plan, seats, totals) {
  if (!count(seats) || !seats) return null
  const rates = plan.id === 'payg' ? pricing.payg_usd : pricing.overage_usd
  let overage = 0, nextCosts = false
  for (const meter of meters) {
    const used = totals[meter] ?? 0
    const allowance = meter === 'verified_outcome' ? null : plan.included?.[meter + 's']
    if (!count(used) || (allowance !== null && !count(allowance))) return null
    const included = allowance === null ? null : allowance * seats
    const extra = included === null ? 0 : Math.max(0, used - included)
    const price = plan.billing?.usage === false ? 0 : rates?.[meter]
    const rate = extra ? price : 0
    if (!Number.isFinite(rate) || rate < 0) return null
    overage += extra * rate * 100
    nextCosts ||= included !== null && used >= included && price > 0
  }
  return {overage: Math.round(overage), nextCosts}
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
async function runningJobs(store, user_id, factories, except) {
  const others = factories.filter(row => row.factory_id !== except)
  async function runningAt({factory_id}) {
    let body = (await store.checkpointOf(user_id, factory_id))?.body
    if (typeof body === 'string') {
      try { body = JSON.parse(body) } catch { body = null }
    }
    return Array.isArray(body?.jobs) ? body.jobs.filter(job => job?.status === 'running').length : 0
  }

  let running = 0
  const batchSize = 8
  for (let i = 0; i < others.length; i += batchSize) {
    const counts = await Promise.all(others.slice(i, i + batchSize).map(runningAt))
    for (const jobs of counts) running += jobs
  }
  return running
}

export const POST = route('POST', async ({user: {user_id}, store, body: {factory_id, epoch}}) => {
  if (!factory_id || !Number.isInteger(epoch)) return json({error: 'missing'}, 400)
  const factories = await store.factories(user_id)
  if (!factories.some(row => row.factory_id === factory_id)) return json({error: 'unlinked'}, 400)

  const entitlement = await store.entitlement(user_id) ?? {}
  const {plan, status, until_at} = entitlement
  const billed = planById(pricing, plan)
  if (billed?.hosted_factory !== true || !['active', 'trialing', 'past_due'].includes(status)) {
    return json({error: 'factory_not_entitled'}, 403)
  }
  if (status === 'past_due' && !withinGrace(until_at)) return json({error: 'past_due'}, 403)

  const period = new Date(Date.now()).toISOString().slice(0, 7)
  const {seats} = seatsOf(billed, entitlement)
  const cap = spendCap(billed, seats, await store.ownCap(user_id))
  const limit = jobLimit(billed)
  const jobs = limit === null ? null : runningJobs(store, user_id, factories, factory_id)
  // A spending refusal can return early. Await the original promise below if we need its error.
  jobs?.catch(() => {})

  if (cap !== null) {
    const month = spent(billed, seats, await store.meterTotals(user_id, period))
    if (month === null) return json({error: 'unavailable'}, 503)
    const {overage, nextCosts} = month
    if (reached(cap, overage, nextCosts)) return json({error: 'spend_cap_reached', cap_cents: cap, overage_cents: overage, period}, 403)
  }

  if (limit !== null) {
    const running = await jobs
    if (running >= limit) return json({error: 'concurrency_limit', limit, running}, 403)
  }

  if (!await store.takeLease({user_id, factory_id, holder: user_id, epoch})) return json({error: 'stale_epoch'}, 409)
  return json({holder: user_id, epoch})
})
