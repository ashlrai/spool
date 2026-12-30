import {seatsOf, withinGrace} from '../../lib/account.mjs'
import {planById} from '../../lib/pricing.mjs'
// The billing view of a plan omits hosted_factory.
import pricing from '../../pricing.json' with {type: 'json'}
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

const meters = ['hosted_factory_hour', 'agent_run', 'compute_minute', 'verified_outcome']
const count = value => Number.isSafeInteger(value) && value >= 0

// The documented default monthly overage cap in cents. An Enterprise contract sets its own.
function spendCap(plan, seats) {
  if (plan.id === 'enterprise') return null
  return (plan.id === 'payg' ? 50 : 100) * seats * 100
}

// The same allowance, seat and rate rules as GET /api/billing/usage: no subscription
// fee, and no outcome charge while outcome billing is off. Null marks unusable usage.
function overageCents(plan, seats, totals) {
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

export const POST = route('POST', async ({user: {user_id}, store, body: {factory_id, epoch}}) => {
  if (!factory_id || !Number.isInteger(epoch)) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)

  const entitlement = await store.entitlement(user_id) ?? {}
  const {plan, status, until_at} = entitlement
  const billed = planById(pricing, plan)
  if (billed?.hosted_factory !== true || !['active', 'trialing', 'past_due'].includes(status)) {
    return json({error: 'factory_not_entitled'}, 403)
  }
  if (status === 'past_due' && !withinGrace(until_at)) return json({error: 'past_due'}, 403)

  const period = new Date(Date.now()).toISOString().slice(0, 7)
  const {seats} = seatsOf(billed, entitlement)
  const cap = spendCap(billed, seats)
  if (cap !== null) {
    const overage = overageCents(billed, seats, await store.meterTotals(user_id, period))
    if (overage === null) return json({error: 'unavailable'}, 503)
    if (overage >= cap) return json({error: 'spend_cap_reached', cap_cents: cap, overage_cents: overage, period}, 403)
  }

  if (!await store.takeLease({user_id, factory_id, holder: user_id, epoch})) return json({error: 'stale_epoch'}, 409)
  return json({holder: user_id, epoch})
})
