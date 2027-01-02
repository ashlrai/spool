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

/** When what is paid for ends. After a payment that failed it is the moment of that, because Stripe
 * begins the next period before it asks for the money. A second try that fails begins no new grace. */
function untilNow(object, row, failed) {
  if (object.status !== 'past_due') return untilOf(object, row?.until_at)
  return row?.status === 'past_due' && row.until_at > 0 && row.until_at <= failed ? Number(row.until_at) : failed
}

/** The price first. What the purchase named stays with a subscription also after its price changed. */
function intervalOf(object, fallback) {
  const given = [object?.items?.data?.[0]?.price?.recurring?.interval, object?.metadata?.interval, fallback]
  return given.find(interval => interval === 'year' || interval === 'month') ?? ''
}

/** The account that an event is about, and what is saved of it. Its customer names it, and so does what was bought. */
async function accountOf(store, object) {
  const known = typeof object.customer === 'string' ? await store.entitlementByCustomer(object.customer) : null
  const userId = known?.user_id || object.client_reference_id || object.metadata?.user_id
  if (typeof userId !== 'string' || !await store.userById(userId)) return null
  return { userId, row: known ?? await store.entitlement(userId) }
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
        const account = await accountOf(ctx.store, object)
        const planId = object.metadata?.plan_id || pricing?.defaultPlan
        if (account && planId) {
          const { userId, row } = account
          await ctx.store.saveEntitlement({
            // A purchase says less than its subscription, such as how many seats it has, and is told a moment
            // later. Its checkout is older than both, so with that time it never outdates the subscription.
            user_id: userId, plan: planId, status: 'active', at: Number.isInteger(object.created) ? object.created : at,
            interval: intervalOf(object, row?.interval),
            until_at: untilOf(object, row?.until_at),
            seats: row?.seats,
            stripe_customer_id: typeof object.customer === 'string' ? object.customer : null,
            stripe_subscription_id: typeof object.subscription === 'string' ? object.subscription : null,
          })
        }
      }
      // A new one says more than its checkout, as how many seats it has. One that waits for its first
      // payment says nothing yet: it could come after the word that the payment is there.
      const begun = ['active', 'trialing'].includes(object.status)
        && (event.type === 'customer.subscription.created' || event.data?.previous_attributes?.status === 'incomplete')
      if (begun || event.type === 'customer.subscription.updated' || event.type === 'customer.subscription.deleted') {
        const customer = typeof object.customer === 'string' ? object.customer : null
        const { userId, row } = await accountOf(ctx.store, object) ?? {}
        // Whatever happens to an earlier subscription says nothing about the one that came after it.
        const other = !begun && subscribed(row?.stripe_subscription_id, row?.status) && row.stripe_subscription_id !== object.id
        if (!other && userId) {
          const priceId = object.items?.data?.[0]?.price?.id
          // One that nobody ever paid for ends with a status, and with no event of its own.
          const ended = event.type === 'customer.subscription.deleted' || ['canceled', 'incomplete_expired'].includes(object.status)
          const planId = ended
            ? pricing?.defaultPlan
            : planFrom(pricing, priceId, object.metadata?.plan_id || row?.plan)
          if (planId) {
            await ctx.store.saveEntitlement({
              user_id: userId, plan: planId, at, ended,
              status: ended ? 'canceled' : (object.status || 'active'),
              interval: ended ? '' : intervalOf(object, row?.interval),
              until_at: ended ? 0 : untilNow(object, row, at ?? Math.floor(ctx.now() / 1000)),
              seats: ended ? 0 : object.items?.data?.[0]?.quantity ?? row?.seats,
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
