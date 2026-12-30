import { readFileSync } from 'node:fs'
import { fail, json } from '../../lib/cloud.mjs'
import { currentSession, readEntitlement, seatsOf } from '../../lib/account.mjs'
import { planById } from '../../lib/pricing.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import defaultPricing from '../../pricing.json' with { type: 'json' }

const bundled = JSON.stringify(defaultPricing)
const meters = ['hosted_factory_hour', 'agent_run', 'compute_minute']
const amount = value => Number.isFinite(value) && value >= 0
const cents = usd => Math.round(usd * 100)
const byPlan = (a, b) => a.plan.localeCompare(b.plan)
const unavailable = () => fail('Pricing is unavailable', 503)

function quotePricing({ pricing, env = process.env, read = readFileSync }) {
  if (pricing) return pricing
  if (env.SPOOL_PRICING?.trim()) {
    try { return JSON.parse(env.SPOOL_PRICING) } catch { /* Try the file. */ }
  }
  if (env.SPOOL_PRICING_FILE?.trim()) {
    try { return JSON.parse(read(env.SPOOL_PRICING_FILE, 'utf8')) } catch { /* Use the bundle. */ }
  }
  return defaultPricing
}

function monthBefore(end) {
  const date = new Date(end * 1000)
  const day = date.getUTCDate()
  date.setUTCDate(0) // Last day of the preceding month, at the same UTC time.
  date.setUTCDate(Math.min(day, date.getUTCDate()))
  return date.getTime() / 1000
}

// The same date and time one year earlier. February 29 goes to February 28.
function yearBefore(end) {
  const date = new Date(end * 1000)
  const month = date.getUTCMonth()
  date.setUTCFullYear(date.getUTCFullYear() - 1)
  if (date.getUTCMonth() !== month) date.setUTCDate(0)
  return date.getTime() / 1000
}

function proratedCents(usd, remaining, duration) {
  const value = cents(usd) * remaining / duration
  // Round half cents to even, as in adapters/plan_change_quote.py.
  const whole = Math.floor(value)
  return value - whole === 0.5 ? whole + whole % 2 : Math.round(value)
}

function quotePlan(params, pricing, row, entitlement, now) {
  const target = planById(pricing, params.get('quote'))
  if (target?.checkout !== true) return fail('checkout_unsupported', 400)
  const minimum = target.per_seat ? target.min_seats ?? 1 : 1
  const annual = row?.interval === 'year'
  const price = annual ? 'annual_usd' : 'monthly_usd'
  if (!Number.isSafeInteger(minimum) || minimum < 1 || (!annual && !amount(target.monthly_usd))) return unavailable()
  const current = planById(pricing, row?.plan)
  const { seats: have, known } = seatsOf(current ?? {}, row)
  // As in the portal: a team keeps its seats unless the customer names a number.
  const raw = params.get('seats') ?? String(target.per_seat ? Math.max(minimum, have) : 1)
  const seats = Number(raw)
  if (!/^\d+$/.test(raw) || seats < minimum || seats > (target.per_seat ? 1000 : 1)) {
    return fail('invalid_seats', 400)
  }

  if (!['active', 'trialing'].includes(row?.status) || !current || current.billing?.plan === false) {
    return fail('no_subscription', 409)
  }
  if (annual) {
    const prices = [current.annual_usd, target.annual_usd]
    if (prices.some(usd => usd !== undefined && usd !== null && !amount(usd))) return unavailable()
    if (prices.some(usd => !amount(usd))) return fail('annual_subscription', 409)
  }
  if (!amount(current[price]) || current[price] === 0) return fail('no_subscription', 409)
  if (current.per_seat && !known) return fail('seats_unknown', 409)
  const end = Number(row.until_at)
  const start = annual ? yearBefore(end) : monthBefore(end)
  if (!Number.isSafeInteger(end) || !(start <= now && now < end)) return fail('period_unknown', 409)

  const credit = proratedCents(current[price] * have, end - now, end - start)
  const charge = proratedCents(target[price] * seats, end - now, end - start)
  if (!Number.isSafeInteger(credit) || !Number.isSafeInteger(charge)) return unavailable()
  return json({ ...entitlement, quote: {
    plan: target.id, seats, period_end: end, estimate: true, ...(annual ? { interval: 'year' } : {}),
    credit_cents: credit, charge_cents: charge, due_cents: charge - credit,
  } })
}

function comparePlans(pricing, totals, repositories, current, interval) {
  const estimates = [], skipped = []
  const annual = interval === 'year'
  for (const plan of pricing.plans) {
    if (plan.checkout !== true) continue
    const limit = plan.included?.linked_repos
    if (Number.isFinite(limit) && limit < repositories) {
      skipped.push({ plan: plan.id, reason: 'linked_repos' })
      continue
    }

    const price = annual ? plan.annual_usd : plan.monthly_usd
    if (annual && price == null) {
      skipped.push({ plan: plan.id, reason: 'annual_unavailable' })
      continue
    }
    const { seats, known } = seatsOf(plan, current)
    const fixed = plan.billing?.plan ?? (plan.monthly_usd > 0)
    if (!Number.isSafeInteger(seats) || seats < 1 || ((fixed || annual) && !amount(price))) return null
    const subscription = fixed ? price * seats : 0
    const fee = annual ? Math.round(subscription * 100 / 12) : cents(subscription)
    const rates = fixed ? pricing.overage_usd : pricing.payg_usd
    let usage = 0
    for (const meter of meters) {
      const used = totals[meter] ?? 0
      const included = plan.included?.[meter + 's']
      if (!used || included === null) continue
      if (fixed && !amount(included)) return null
      const units = fixed ? Math.max(0, used - included * seats) : used
      if (!units) continue
      const rate = rates?.[meter]
      if (!amount(rate)) return null
      usage += units * rate
    }
    // Keep fractional cents until all metered usage has been added.
    const extra = cents(usage)
    let outcome = 0
    if (plan.billing?.outcome === true) {
      const { price_usd, monthly_cap } = pricing.outcome ?? {}
      if (!amount(price_usd) || !amount(monthly_cap)) return null
      const price = cents(price_usd)
      const cap = cents(monthly_cap)
      if (price) outcome = price * Math.min(totals.verified_outcome ?? 0, Math.floor(cap / price))
    }
    if (!Number.isSafeInteger(fee + extra + outcome)) return null
    estimates.push({
      plan: plan.id, seats, seats_estimated: !known,
      ...(annual ? { annual_usd: cents(subscription) / 100 } : {}),
      plan_usd: fee / 100, usage_usd: extra / 100, outcome_usd: outcome / 100,
      total_usd: (fee + extra + outcome) / 100,
    })
  }
  estimates.sort((a, b) => a.total_usd - b.total_usd || byPlan(a, b))
  return { estimates, skipped: skipped.sort(byPlan), estimate: true, interval }
}

export function handler(options = {}) {
  return async function GET(request) {
    const params = new URL(request.url).searchParams
    const compare = params.get('compare') === '1'
    const quote = params.has('quote')
    // Keep the source selected by the account loader, which drops meter rates and allowances.
    const env = options.env ?? process.env
    let source = env.SPOOL_PRICING
    const read = (file, encoding) => {
      source = file === env.SPOOL_PRICING_FILE ? (options.read ?? readFileSync)(file, encoding) : null
      return source ?? bundled
    }
    let settings = options
    if (compare) settings = { ...options, read }
    else if (quote) {
      const pricing = quotePricing(options)
      const valid = Array.isArray(pricing?.plans) && pricing.plans.every(plan => typeof plan?.id === 'string')
      settings = { ...options, pricing: valid ? pricing : null }
    }
    const ctx = runtime(settings)
    const blocked = await guard(request, '/api/account/entitlements', 'GET', ctx)
    if (blocked) return blocked
    const now = ctx.now()
    const current = await currentSession(request, ctx.store, now, ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    if (quote && compare) return fail('Invalid request', 400)
    const userId = current.user.user_id
    if (quote) {
      if (!settings.pricing) return unavailable()
      // Use the same stored period and plan for the quote and the public entitlement.
      const row = await ctx.store.entitlement(userId)
      const entitlement = await readEntitlement({ entitlement: () => row }, userId, settings.pricing)
      return quotePlan(params, settings.pricing, row, entitlement, Math.floor(now / 1000))
    }
    const entitlement = await readEntitlement(ctx.store, userId, ctx.pricing)
    if (!compare) return json(entitlement)
    const [interval, repeatedInterval] = params.getAll('interval')
    if (repeatedInterval !== undefined || ![undefined, 'month', 'year'].includes(interval)) {
      return fail('Invalid request', 400)
    }
    if (!ctx.pricing) return unavailable()
    const pricing = options.pricing ?? (source ? JSON.parse(source) : defaultPricing)
    const period = new Date(now).toISOString().slice(0, 7)
    const [totals, factories] = await Promise.all([ctx.store.meterTotals(userId, period), ctx.store.factories(userId)])
    const currentPlan = { plan: entitlement.planId, seats: entitlement.seats }
    const comparison = comparePlans(pricing, totals, factories.length, currentPlan, interval)
    return comparison ? json({ ...entitlement, comparison }) : unavailable()
  }
}
export const GET = handler()
