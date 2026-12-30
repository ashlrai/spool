import { fail, hostOk, json, readRaw } from '../../lib/cloud.mjs'
import { pricingOf, subscribed } from '../../lib/account.mjs'
import { runtime } from '../../lib/runtime.mjs'
import { planByPrice } from '../../lib/pricing.mjs'
import { verifyStripe } from '../../lib/stripe.mjs'

function planFrom(pricing, priceId, fallback) {
  return planByPrice(pricing, priceId)?.id || fallback || pricing?.defaultPlan || null
}

function checkoutActivatesPlan(type, session) {
  if (session.mode === 'payment') return false // Credit packs leave the subscription alone.
  if (type === 'checkout.session.async_payment_succeeded') return true
  if (type !== 'checkout.session.completed') return false
  // Older checkout events omit the payment status.
  const status = session.payment_status
  return status === undefined || status === 'paid' || status === 'no_payment_required'
}

function untilOf(object, fallback = 0) {
  const end = object?.items?.data?.[0]?.current_period_end ?? object?.current_period_end
  return Number(end) || fallback || 0
}

function intervalOf(object, fallback = '') {
  const named = object?.metadata?.interval
  if (named === 'year' || named === 'month') return named
  const recurring = object?.items?.data?.[0]?.price?.recurring?.interval
  if (recurring === 'year' || recurring === 'month') return recurring
  return fallback === 'year' || fallback === 'month' ? fallback : ''
}

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    if (request.method !== 'POST') return fail('Method not allowed', 405, { Allow: 'POST' })
    if (!hostOk(request, '/api/billing/webhook')) return fail('Not found', 404)
    if (!ctx.store || !ctx.env.STRIPE_WEBHOOK_SECRET) return fail('Webhook is unavailable', 503)
    try { await ctx.store.ready() } catch { return fail('Webhook is unavailable', 503) }
    const raw = await readRaw(request)
    if (raw.error) return fail('Invalid request', raw.error)
    if (!verifyStripe(raw.value, request.headers.get('stripe-signature'), ctx.env.STRIPE_WEBHOOK_SECRET, ctx.now())) {
      return fail('Invalid signature', 400)
    }
    let event
    try { event = JSON.parse(raw.value) } catch { return fail('Invalid request', 400) }
    if (!event || typeof event.id !== 'string' || typeof event.type !== 'string') return fail('Invalid request', 400)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const object = event.data?.object ?? {}
    // Stripe promises no order, and sends an event again for days if it could not be saved.
    const at = Number.isInteger(event.created) ? event.created : undefined
    try {
      if (await ctx.store.hasEvent(event.id)) return json({ received: true, duplicate: true })
      if (checkoutActivatesPlan(event.type, object)) {
        const userId = object.client_reference_id || object.metadata?.user_id
        if (typeof userId === 'string' && await ctx.store.userById(userId)) {
          const planId = object.metadata?.plan_id || pricing?.defaultPlan
          if (planId) {
            const row = await ctx.store.entitlement(userId)
            await ctx.store.saveEntitlement({
              user_id: userId, plan: planId, status: 'active', at,
              interval: intervalOf(object, row?.interval),
              until_at: untilOf(object, row?.until_at),
              stripe_customer_id: typeof object.customer === 'string' ? object.customer : null,
              stripe_subscription_id: typeof object.subscription === 'string' ? object.subscription : null,
            })
          }
        }
      }
      if (event.type === 'customer.subscription.updated' || event.type === 'customer.subscription.deleted') {
        const customer = typeof object.customer === 'string' ? object.customer : null
        const row = customer ? await ctx.store.entitlementByCustomer(customer) : null
        const userId = row?.user_id || object.metadata?.user_id
        // The end of an earlier subscription says nothing about the one that came after it.
        const other = subscribed(row?.stripe_subscription_id, row?.status) && row.stripe_subscription_id !== object.id
        if (!other && typeof userId === 'string' && await ctx.store.userById(userId)) {
          const priceId = object.items?.data?.[0]?.price?.id
          const planId = event.type === 'customer.subscription.deleted'
            ? pricing?.defaultPlan
            : planFrom(pricing, priceId, object.metadata?.plan_id || row?.plan)
          if (planId) {
            await ctx.store.saveEntitlement({
              user_id: userId, plan: planId, at,
              status: event.type === 'customer.subscription.deleted' ? 'canceled' : (object.status || 'active'),
              interval: event.type === 'customer.subscription.deleted' ? '' : intervalOf(object, row?.interval),
              until_at: event.type === 'customer.subscription.deleted' ? 0 : untilOf(object, row?.until_at),
              stripe_customer_id: customer, stripe_subscription_id: typeof object.id === 'string' ? object.id : row?.stripe_subscription_id ?? null,
            })
          }
        }
      }
      // Only now, so that Stripe sends again what could not be saved. To save it twice changes nothing.
      await ctx.store.takeEvent(event.id)
    } catch { return fail('Webhook is unavailable', 503) }
    return json({ received: true })
  }
}
export const POST = handler()
