/** Session lookup, entitlements and plan quotas. */
import { bearer, cookie, csrfFrom, equal, fail, hmac, originOk, sessionCookie, sha256 } from './cloud.mjs'
import { loadPricing, planById } from './pricing.mjs'

export async function currentSession(request, store, now, secret) {
  const token = bearer(request) || cookie(request, sessionCookie)
  if (!token) return null
  const session = await store.sessionByHash(sha256(token), now)
  if (!session) return null
  const user = await store.userById(session.user_id)
  if (!user) return null
  return { token, session: { ...session, csrf: hmac(secret, 'csrf:' + token) }, user }
}

export function requireBrowser(request) {
  return originOk(request) ? null : fail('Forbidden', 403)
}

export function requireCsrf(request, session, body) {
  const given = csrfFrom(request, body)
  return given && equal(given, session.csrf) ? null : fail('Forbidden', 403)
}

/** What Stripe calls a subscription that is over. All others still bill, or will again. */
const over = new Set(['canceled', 'incomplete_expired', 'inactive'])
export const subscribed = (subscription, status) => Boolean(subscription) && !over.has(status)

/** Whether this account may buy a plan. The setting is `open` for everybody, or names GitHub user IDs. Without it nobody may. */
export function mayBuy(user, env) {
  const named = (env.SPOOL_CLOUD_CHECKOUT ?? '').split(/[\s,]+/).filter(Boolean)
  return named.includes('open') || named.includes(String(user.github_id))
}

/** The seats of a plan that this customer pays for, and whether Stripe said how many. Until then it is the least that the plan sells. */
export function seatsOf(plan, row) {
  if (plan.per_seat !== true) return { seats: 1, known: row?.plan === plan.id && Number(row?.seats) > 0 }
  const paid = row?.plan === plan.id ? Number(row.seats) || 0 : 0
  return { seats: Math.max(plan.min_seats, paid), known: paid > 0 }
}

/** How many seconds a payment that failed is forgiven. A setting that is no such number forgives nothing. */
export function graceSeconds(env = process.env) {
  const grace = Number(env.SPOOL_PAST_DUE_GRACE_SECONDS ?? 259200)
  return Number.isSafeInteger(grace) && grace > 0 ? grace : 0
}

/** Whether a payment that failed is still forgiven. `until` is when it failed. */
export const withinGrace = (until, env) => Number(until) > 0 && Number(until) > Math.floor(Date.now() / 1000) - graceSeconds(env)

export async function readEntitlement(store, userId, pricing) {
  const row = await store.entitlement(userId)
  const planId = row?.plan || pricing?.defaultPlan || null
  const plan = planById(pricing, planId)
  return {
    planId,
    planName: plan?.name ?? null,
    // Somebody can be a customer and have bought nothing yet.
    status: row?.plan && row.status || (planId ? 'active' : 'inactive'),
    seats: Number(row?.seats) || 0,
    stripeCustomerId: row?.stripe_customer_id ?? null,
    stripeSubscriptionId: row?.stripe_subscription_id ?? null,
  }
}

export async function checkQuota(store, userId, name, pricing) {
  // The two reads do not need each other. Usage is read at once when some plan has this quota.
  const usage = pricing?.plans.some(plan => plan.quotas && name in plan.quotas) ? store.usage(userId, name) : null
  // Its error counts only where the answer needs it, at the await below.
  usage?.catch(() => {})
  const entitlement = await readEntitlement(store, userId, pricing)
  const plan = planById(pricing, entitlement.planId)
  if (!plan || !(name in plan.quotas)) return { ok: false, reason: 'unknown' }
  const limit = plan.quotas[name]
  const used = await usage
  if (entitlement.status !== 'active' && entitlement.status !== 'trialing') return { ok: false, reason: 'inactive', limit, used }
  return { ok: used < limit, reason: used < limit ? null : 'quota', limit, used }
}

export async function limited(store, bucket, max, now, windowMs = 60_000) {
  const windowStart = Math.floor(now / windowMs) * windowMs
  const count = await store.hitLimit(bucket, windowStart)
  return count > max
}

export function pricingOf(options) {
  return loadPricing(options)
}
