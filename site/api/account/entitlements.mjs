import { readFileSync } from 'node:fs'
import { fail, json } from '../../lib/cloud.mjs'
import { currentSession, readEntitlement } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import defaultPricing from '../../pricing.json' with { type: 'json' }

const bundled = JSON.stringify(defaultPricing)
const meters = ['hosted_factory_hour', 'agent_run', 'compute_minute']
const cents = usd => Math.round(usd * 100)
const byPlan = (a, b) => a.plan.localeCompare(b.plan)

function comparePlans(pricing, totals, repositories) {
  const estimates = [], skipped = []
  for (const plan of pricing.plans) {
    if (plan.checkout !== true) continue
    const { linked_repos } = plan.included
    if (Number.isFinite(linked_repos) && linked_repos < repositories) {
      skipped.push({ plan: plan.id, reason: 'linked_repos' })
      continue
    }

    const seats = plan.per_seat ? plan.min_seats : 1
    const fixed = plan.billing?.plan ?? plan.monthly_usd > 0
    const fee = fixed ? cents(plan.monthly_usd * seats) : 0
    const rates = fixed ? pricing.overage_usd : pricing.payg_usd
    let usage = 0
    for (const meter of meters) {
      const used = totals[meter] ?? 0
      const included = plan.included[meter + 's']
      if (!used || included === null) continue
      const units = fixed ? Math.max(0, used - included * seats) : used
      if (units) usage += units * rates[meter]
    }
    // Keep fractional cents until all metered usage has been added.
    const extra = cents(usage)
    let outcome = 0
    if (plan.billing?.outcome) {
      const price = cents(pricing.outcome.price_usd)
      const cap = cents(pricing.outcome.monthly_cap)
      if (price) outcome = price * Math.min(totals.verified_outcome ?? 0, Math.floor(cap / price))
    }
    estimates.push({
      plan: plan.id, seats, seats_estimated: true,
      plan_usd: fee / 100, usage_usd: extra / 100, outcome_usd: outcome / 100,
      total_usd: (fee + extra + outcome) / 100,
    })
  }
  estimates.sort((a, b) => a.total_usd - b.total_usd || byPlan(a, b))
  return { estimates, skipped: skipped.sort(byPlan), estimate: true }
}

export function handler(options = {}) {
  return async function GET(request) {
    const compare = new URL(request.url).searchParams.get('compare') === '1'
    // Keep the source selected by the account loader, which drops meter rates and allowances.
    const env = options.env ?? process.env
    let source = env.SPOOL_PRICING
    const ctx = runtime(compare ? { ...options, read(file, encoding) {
      source = file === env.SPOOL_PRICING_FILE ? (options.read ?? readFileSync)(file, encoding) : bundled
      return source
    } } : options)
    const blocked = await guard(request, '/api/account/entitlements', 'GET', ctx)
    if (blocked) return blocked
    const now = ctx.now()
    const current = await currentSession(request, ctx.store, now, ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const userId = current.user.user_id
    const entitlement = await readEntitlement(ctx.store, userId, ctx.pricing)
    if (!compare) return json(entitlement)
    if (!ctx.pricing) return fail('Pricing is unavailable', 503)
    const pricing = options.pricing ?? JSON.parse(source)
    const period = new Date(now).toISOString().slice(0, 7)
    const [totals, factories] = await Promise.all([ctx.store.meterTotals(userId, period), ctx.store.factories(userId)])
    return json({ ...entitlement, comparison: comparePlans(pricing, totals, factories.length) })
  }
}
export const GET = handler()
