import { readFileSync } from 'node:fs'
import { checkQuota, currentSession, readEntitlement, seatsOf } from '../../lib/account.mjs'
import { fail, json } from '../../lib/cloud.mjs'
import { planById } from '../../lib/pricing.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import bundledPricing from '../../pricing.json' with { type: 'json' }

const bundledSource = JSON.stringify(bundledPricing)
const meters = ['agent_run', 'compute_minute', 'hosted_factory_hour']
const count = value => Number.isSafeInteger(value) && value >= 0
const unavailable = () => fail('Usage is unavailable', 503)

function forecast(now, used, remaining) {
  const year = now.getUTCFullYear(), month = now.getUTCMonth()
  const elapsed = now - Date.UTC(year, month)
  const reset = Date.UTC(year, month + 1)
  let exhausts_at = null
  if (remaining === 0) {
    exhausts_at = now.toISOString()
  } else if (remaining !== null && used > 0 && elapsed > 0) {
    const rate = used / elapsed
    const projected = Math.ceil((now.getTime() + remaining / rate) / 1000) * 1000
    if (projected < reset) exhausts_at = new Date(projected).toISOString()
  }
  return { resets_at: new Date(reset).toISOString(), exhausts_at, before_reset: exhausts_at !== null }
}

async function quota(request, options) {
  // The account loader normalizes plans and drops included usage. Keep its selected source.
  const env = options.env ?? process.env
  let source = env.SPOOL_PRICING
  const ctx = runtime({ ...options, read(file, encoding) {
    source = file === env.SPOOL_PRICING_FILE ? (options.read ?? readFileSync)(file, encoding) : bundledSource
    return source
  } })
  const blocked = await guard(request, '/api/account/quota', 'GET', ctx)
  if (blocked) return blocked
  const now = ctx.now()
  const current = await currentSession(request, ctx.store, now, ctx.env.SESSION_SECRET)
  if (!current) return fail('Sign in required', 401)
  const params = new URL(request.url).searchParams
  const name = params.get('name')
  const all = params.get('all') === '1'
  if (all ? name !== null : !name || !/^[a-z][a-z0-9_]{0,31}$/.test(name)) return fail('Invalid request', 400)
  const userId = current.user.user_id
  const meter = meters.find(key => key + 's' === name)
  const wants = params.getAll('need')
  const need = wants.length === 1 && /^\d+$/.test(wants[0]) ? Number(wants[0]) : null
  if ((wants.length && (!Number.isSafeInteger(need) || need < 1)) || (need !== null && (all || !meter)))
    return fail('Invalid request', 400)
  if (!all && !meter) {
    const result = await checkQuota(ctx.store, userId, name, ctx.pricing)
    return json(result, result.ok ? 200 : 403)
  }

  if (!ctx.pricing) return unavailable()
  const { planId, status, seats: paid } = await readEntitlement(ctx.store, userId, ctx.pricing)
  const plan = planById(options.pricing ?? JSON.parse(source), planId)
  if (!plan) return unavailable()
  const { seats } = seatsOf(plan, { plan: planId, seats: paid })
  if (!count(seats) || !seats) return unavailable()
  const keys = all ? meters : [meter]
  const limits = keys.map(key => {
    const allowance = plan.included?.[key + 's']
    if (allowance !== null && !count(allowance)) return
    const limit = allowance === null ? null : allowance * seats
    return limit === null || count(limit) ? limit : undefined
  })
  if (limits.includes(undefined)) return unavailable()

  const date = new Date(now)
  const period = date.toISOString().slice(0, 7)
  const totals = await ctx.store.meterTotals(userId, period)
  if (!totals || typeof totals !== 'object' || Array.isArray(totals)) return unavailable()
  const active = status === 'active' || status === 'trialing'
  const results = {}
  for (const [index, key] of keys.entries()) {
    const limit = limits[index]
    const used = Object.hasOwn(totals, key) ? totals[key] : 0
    if (!count(used)) return unavailable()
    const remaining = limit === null ? null : Math.max(0, limit - used)
    const reason = !active ? 'inactive' : remaining === 0 ? 'quota' : null
    const result = { ok: !reason, reason, limit, used, remaining, period }
    if (need !== null) {
      const fits = active && (remaining === null || need <= remaining)
      result.requested = need
      result.fits = fits
      if (!fits) { result.ok = false; result.reason = reason ?? 'quota' }
    }
    if (params.get('forecast') === '1') result.forecast = forecast(date, used, remaining)
    results[key + 's'] = result
  }
  if (all) return json({ period, meters: results }, 200)
  const result = results[name]
  return json(result, result.reason ? 403 : 200)
}

export function handler(options = {}) {
  return async function GET(request) {
    try { return await quota(request, options) } catch { return unavailable() }
  }
}
export const GET = handler()
