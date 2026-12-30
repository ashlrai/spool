import { fail, hostOk, json, readRaw } from '../../lib/cloud.mjs'
import { pricingOf } from '../../lib/account.mjs'
import { runtime } from '../../lib/runtime.mjs'
import { verifyStripe } from '../../lib/stripe.mjs'

function planFrom(pricing, priceId, fallback) {
  return pricing?.plans.find(plan => plan.stripePriceId === priceId)?.id || fallback || pricing?.defaultPlan || null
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
    await ctx.store.ready()
    const raw = await readRaw(request)
    if (raw.error) return fail('Invalid request', raw.error)
    if (!verifyStripe(raw.value, request.headers.get('stripe-signature'), ctx.env.STRIPE_WEBHOOK_SECRET, ctx.now())) {
      return fail('Invalid signature', 400)
    }
    let event
    try { event = JSON.parse(raw.value) } catch { return fail('Invalid request', 400) }
    if (!event || typeof event.id !== 'string' || typeof event.type !== 'string') return fail('Invalid request', 400)
    if (!await ctx.store.takeEvent(event.id)) return json({ received: true, duplicate: true })
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const object = event.data?.object ?? {}
    try {
      if (event.type === 'checkout.session.completed') {
        const userId = object.client_reference_id || object.metadata?.user_id
        if (typeof userId === 'string' && await ctx.store.userById(userId)) {
          const planId = object.metadata?.plan_id || pricing?.defaultPlan
          if (planId) {
            await ctx.store.saveEntitlement({
              user_id: userId, plan: planId, status: 'active',
              interval: intervalOf(object),
              until_at: Number(object.current_period_end) || 0,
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
        if (typeof userId === 'string' && await ctx.store.userById(userId)) {
          const priceId = object.items?.data?.[0]?.price?.id
          const planId = event.type === 'customer.subscription.deleted'
            ? pricing?.defaultPlan
            : planFrom(pricing, priceId, object.metadata?.plan_id || row?.plan)
          if (planId) {
            await ctx.store.saveEntitlement({
              user_id: userId, plan: planId,
              status: event.type === 'customer.subscription.deleted' ? 'canceled' : (object.status || 'active'),
              interval: event.type === 'customer.subscription.deleted' ? '' : intervalOf(object, row?.interval),
              until_at: event.type === 'customer.subscription.deleted' ? 0 : (Number(object.current_period_end) || row?.until_at || 0),
              stripe_customer_id: customer, stripe_subscription_id: typeof object.id === 'string' ? object.id : row?.stripe_subscription_id ?? null,
            })
          }
        }
      }
    } catch { return fail('Webhook is unavailable', 503) }
    return json({ received: true })
  }
}
export const POST = handler()
