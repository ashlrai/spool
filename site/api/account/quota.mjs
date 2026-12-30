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
  const name = new URL(request.url).searchParams.get('name')
  if (!name || !/^[a-z][a-z0-9_]{0,31}$/.test(name)) return fail('Invalid request', 400)
  const userId = current.user.user_id
  const meter = meters.find(key => key + 's' === name)
  if (!meter) {
    const result = await checkQuota(ctx.store, userId, name, ctx.pricing)
    return json(result, result.ok ? 200 : 403)
  }

  if (!ctx.pricing) return unavailable()
  const { planId, status, seats: paid } = await readEntitlement(ctx.store, userId, ctx.pricing)
  const plan = planById(options.pricing ?? JSON.parse(source), planId)
  if (!plan) return unavailable()
  const { seats } = seatsOf(plan, { plan: planId, seats: paid })
  const allowance = plan.included?.[name]
  if (!count(seats) || !seats || (allowance !== null && !count(allowance))) return unavailable()
  const limit = allowance === null ? null : allowance * seats
  if (limit !== null && !count(limit)) return unavailable()

  const period = new Date(now).toISOString().slice(0, 7)
  const totals = await ctx.store.meterTotals(userId, period)
  if (!totals || typeof totals !== 'object' || Array.isArray(totals)) return unavailable()
  const used = Object.hasOwn(totals, meter) ? totals[meter] : 0
  if (!count(used)) return unavailable()
  const remaining = limit === null ? null : Math.max(0, limit - used)
  const active = status === 'active' || status === 'trialing'
  const reason = !active ? 'inactive' : remaining === 0 ? 'quota' : null
  return json({ ok: !reason, reason, limit, used, remaining, period }, reason ? 403 : 200)
}

export function handler(options = {}) {
  return async function GET(request) {
    try { return await quota(request, options) } catch { return unavailable() }
  }
}
export const GET = handler()
