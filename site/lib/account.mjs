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

export async function readEntitlement(store, userId, pricing) {
  const row = await store.entitlement(userId)
  const planId = row?.plan || pricing?.defaultPlan || null
  const plan = planById(pricing, planId)
  return {
    planId,
    planName: plan?.name ?? null,
    status: row?.status || (planId ? 'active' : 'inactive'),
    stripeCustomerId: row?.stripe_customer_id ?? null,
    stripeSubscriptionId: row?.stripe_subscription_id ?? null,
  }
}

export async function checkQuota(store, userId, name, pricing) {
  const entitlement = await readEntitlement(store, userId, pricing)
  const plan = planById(pricing, entitlement.planId)
  if (!plan || !(name in plan.quotas)) return { ok: false, reason: 'unknown' }
  if (entitlement.status !== 'active' && entitlement.status !== 'trialing') return { ok: false, reason: 'inactive', limit: plan.quotas[name], used: await store.usage(userId, name) }
  const used = await store.usage(userId, name)
  const limit = plan.quotas[name]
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
