import { readFileSync } from 'node:fs'
import { currentSession, seatsOf } from '../../lib/account.mjs'
import { equal, fail, hostOk, json, readJson, secretOk, sha256 } from '../../lib/cloud.mjs'
import { planById } from '../../lib/pricing.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import { reached, spendCap } from '../../lib/spend.mjs'
import { openStore } from '../../lib/store.mjs'

const path = '/api/billing/usage'
const meters = ['hosted_factory_hour', 'agent_run', 'compute_minute', 'verified_outcome']
const validPeriod = value => typeof value === 'string' && /^\d{4}-(0[1-9]|1[0-2])$/.test(value)
const count = value => Number.isSafeInteger(value) && value >= 0
const amount = value => Number.isFinite(value) && value >= 0
const unavailable = () => fail('Usage is unavailable', 503)

function valid(row) {
  return typeof row?.user_id === 'string' && /^[\w-]+$/.test(row.user_id)
    && meters.includes(row.meter) && validPeriod(row.period)
    && count(row.sequence) && count(row.units)
}

async function record(request, options) {
  if (!hostOk(request, path)) return fail('Not found', 404)
  const token = (options.env ?? process.env).SPOOL_METER_TOKEN
  if (!secretOk(token)) return unavailable()
  // Compare fixed-size digests even when the supplied token has a different length.
  const authorization = request.headers.get('authorization') ?? ''
  if (!equal(sha256(authorization), sha256('Bearer ' + token))) return fail('Unauthorized', 401)

  const body = await readJson(request, 65536)
  if (body.error) return fail('Invalid request', body.error)
  const { records } = body.value
  if (!Array.isArray(records) || !records.length || records.length > 100 || !records.every(valid)) {
    return fail('Invalid usage records', 400)
  }
  const store = openStore(options)
  if (!store) return unavailable()
  await store.ready()
  const result = await store.recordUsage(records)
  if (result.error === 'conflict') return fail('Usage already recorded with different units', 409)
  if (result.error === 'unknown_user') return fail('Unknown user', 400)
  return json(result)
}

function outcomeEstimate(settings, used, billable) {
  const price = used ? settings?.price_usd : 0
  const cap = used ? settings?.monthly_cap : 0
  if (!amount(price) || !amount(cap)) return null
  // A decimal cap can divide just below a whole fee, e.g. 0.30 / 0.10.
  const limit = price === 0 ? used : cap / price
  const fees = Math.min(used, Math.floor(limit + limit * Number.EPSILON))
  const estimated = Math.round(fees * price * 100)
  return { used, estimated_cents: estimated, billable_cents: billable ? estimated : 0, capped: fees < used }
}

// The same limit that POST /api/cloud/lease keeps to.
function spendCapReport(cap, overage, nextCosts, projection) {
  if (cap === null) {
    return { cap_cents: null, remaining_cents: null, state: 'unlimited', projected_to_reach: false }
  }
  return {
    cap_cents: cap,
    remaining_cents: Math.max(0, cap - overage),
    state: reached(cap, overage, nextCosts) ? 'reached' : cap && overage * 100 >= cap * 80 ? 'warning' : 'ok',
    projected_to_reach: projection !== null && reached(cap, projection.overage_cents, projection.overage_cents > 0),
  }
}

function reportMonth(query, now) {
  const current = now.toISOString().slice(0, 7)
  const periods = query.getAll('period')
  if (!periods.length) return { period: current }
  const period = periods[0]
  const oldest = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - 11)).toISOString().slice(0, 7)
  if (periods.length > 1 || !validPeriod(period) || period < oldest || period > current) return null
  return { period, past: period < current, estimate: true }
}

function csv(period, usage) {
  const rows = ['period,meter,used,included,extra,overage_cents']
  for (const meter of meters) {
    const { used, included, extra, overage_cents } = usage[meter]
    rows.push([period, meter, used, included, extra, overage_cents].join(','))
  }
  return new Response(rows.join('\r\n') + '\r\n', { headers: {
    'Content-Type': 'text/csv; charset=utf-8',
    'Content-Disposition': `attachment; filename="spool-usage-${period}.csv"`,
    'Cache-Control': 'no-store', 'Vercel-CDN-Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff', 'Cross-Origin-Resource-Policy': 'same-origin',
  } })
}

function summary(pricing, plan, entitlement, totals, now, month, format, ownCap) {
  const interval = entitlement?.interval === 'year' ? 'year' : 'month'
  const { seats, known } = seatsOf(plan, entitlement)
  if (!count(seats) || !seats) return unavailable()
  const price = plan.contact ? null : interval === 'year' ? plan.annual_usd : plan.monthly_usd
  if (price !== null && !amount(price)) return unavailable()
  const subscription = price === null ? null : Math.round(price * seats * 100)
  const annual = interval === 'year' ? subscription : null
  const fee = annual === null ? subscription : Math.round(annual / 12)
  const lines = [{ kind: 'plan', amount_cents: fee }]
  const rates = plan.id === 'payg' ? pricing.payg_usd : pricing.overage_usd
  const usage = {}, alerts = []
  const start = Date.UTC(now.getUTCFullYear(), now.getUTCMonth())
  const end = Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1)
  // What a plan includes is used up once. So the use goes on at its pace, and not what goes beyond
  // the plan. The first hours say too little about a whole month, so they count as a day.
  const elapsed = month.past ? 0 : now - start
  const pace = elapsed && (end - start) / Math.max(elapsed, 24 * 3600 * 1000)
  let overage = 0, ahead = 0, nextCosts = false
  for (const meter of meters) {
    const used = totals[meter] ?? 0
    const allowance = meter === 'verified_outcome' ? null : plan.included?.[meter + 's']
    if (!count(used) || (allowance !== null && !count(allowance))) return unavailable()
    const included = allowance === null ? null : allowance * seats
    const extra = included === null ? 0 : Math.max(0, used - included)
    const more = included === null ? 0 : Math.max(0, used * pace - included)
    const price = plan.billing?.usage === false ? 0 : rates?.[meter]
    const rate = extra || more ? price : 0
    if (!amount(rate)) return unavailable()
    // Pay as you go can cost a fraction of a cent per minute.
    const cents = extra * rate * 100
    overage += cents
    ahead += more * rate * 100
    nextCosts ||= included !== null && used >= included && price > 0
    usage[meter] = { used, included, extra, overage_cents: Math.round(cents) }
    if (meter !== 'verified_outcome') lines.push({ kind: 'overage', meter, amount_cents: usage[meter].overage_cents })
    for (const percent of pricing.alert_percents ?? [50, 80, 100]) {
      if (included > 0 && used * 100 >= included * percent) alerts.push({ kind: 'included', meter, percent })
    }
  }

  if (format === 'csv') return csv(month.period, usage)
  const outcome = outcomeEstimate(pricing.outcome, usage.verified_outcome.used, plan.billing?.outcome === true)
  if (!outcome) return unavailable()
  lines.push({ kind: 'outcome', meter: 'verified_outcome', amount_cents: outcome.billable_cents })
  const total = cents => fee === null ? null : fee + cents + outcome.billable_cents
  const overageCents = Math.round(overage)
  let projection = null
  if (!month.past) {
    const projected = Math.round(ahead)
    projection = { is_projection: true, overage_cents: projected, total_cents: total(projected) }
  }
  return json({
    ...month, plan: plan.id, seats, seats_estimated: plan.per_seat === true && !known,
    meters: usage, overage_cents: overageCents, alerts,
    invoice_preview: { interval, annual, outcome, lines, total_cents: total(overageCents) },
    projection,
    ...(ownCap === undefined ? {} : { spend_cap: spendCapReport(spendCap(plan, seats, ownCap), overageCents, nextCosts, projection) }),
  })
}

async function report(request, options) {
  // The account pricing loader chooses the file but drops meter rates and allowances.
  // Keep the source it actually selected, including inline overrides.
  let source = (options.env ?? process.env).SPOOL_PRICING
  const ctx = runtime({ ...options, read(file, encoding) {
    source = (options.read ?? readFileSync)(file, encoding)
    return source
  } })
  const blocked = await guard(request, path, 'GET', ctx)
  if (blocked) return blocked
  const now = ctx.now()
  const current = !request.headers.has('authorization') && await currentSession(request, ctx.store, now, ctx.env.SESSION_SECRET)
  if (!current) return fail('Sign in required', 401)
  const date = new Date(now)
  const query = new URL(request.url).searchParams
  const month = reportMonth(query, date)
  if (!month) return fail('Invalid usage period', 400)
  const formats = query.getAll('format')
  if (formats.length > 1 || (formats.length && formats[0] !== 'csv')) return fail('Invalid usage format', 400)
  if (!ctx.pricing) return unavailable()
  const userId = current.user.user_id
  const entitlement = await ctx.store.entitlement(userId)
  const pricing = options.pricing ?? JSON.parse(source)
  const plan = planById(pricing, entitlement?.plan || ctx.pricing.defaultPlan)
  if (!plan) return unavailable()
  const totals = await ctx.store.meterTotals(userId, month.period)
  const ownCap = query.get('spend_cap') === '1' ? await ctx.store.ownCap(userId) : undefined
  return summary(pricing, plan, entitlement, totals, date, month, formats[0], ownCap)
}

export function handler(options = {}) {
  return async request => {
    try {
      if (request.method === 'POST') return await record(request, options)
      if (request.method === 'GET') return await report(request, options)
      return fail('Method not allowed', 405, { Allow: 'GET, POST' })
    } catch { return unavailable() }
  }
}

export const GET = handler()
export const POST = handler()
