import { fail, json, origin, readJson, sha256 } from '../../lib/cloud.mjs'
import { currentSession, mayBuy, pricingOf, readEntitlement, requireCsrf, subscribed } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import { stripeForm } from '../../lib/stripe.mjs'

const mostSeats = 1000

function acceptsSeats(plan, seats) {
  return plan.perSeat
    ? Number.isInteger(seats) && seats >= plan.minSeats && seats <= mostSeats
    : seats === 1
}

/** The customer at Stripe that an account buys everything with. It is there before the first purchase,
 * because Stripe makes a new one for each checkout that names none. Two presses at once make one.
 * `gone` is one that Stripe does not know any more. It is in the key, or Stripe would answer with it again. */
async function customerOf(ctx, userId, gone) {
  const { id } = await stripeForm(ctx.fetcher, ctx.env.STRIPE_SECRET_KEY, '/v1/customers', { metadata: { user_id: userId } },
    { 'Idempotency-Key': 'customer-' + sha256(JSON.stringify([userId, gone])) })
  if (typeof id !== 'string') throw new Error('stripe')
  return ctx.store.keepCustomer(userId, id, gone)
}

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/billing/checkout', 'POST', ctx, { browser: true, limit: 10, bucket: 'billing-checkout' })
    if (blocked) return blocked
    const body = await readJson(request)
    if (body.error) return fail('Invalid request', body.error)
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const csrf = requireCsrf(request, current.session, body.value)
    if (csrf) return csrf
    if (!mayBuy(current.user, ctx.env)) return fail('checkout_closed', 403)
    const requestId = body.value.client_request_id
    if (requestId !== undefined && (typeof requestId !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(requestId))) {
      return fail('Invalid request', 400)
    }
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const planId = typeof body.value.plan === 'string' ? body.value.plan : ''
    const plan = pricing?.plans.find(item => item.id === planId)
    const { interval = 'month', seats = plan?.minSeats } = body.value
    if (plan?.checkout === false || !['month', 'year'].includes(interval)) return fail('Invalid request', 400)
    if (plan && !acceptsSeats(plan, seats)) {
      return fail(plan.perSeat ? `${plan.name} has at least ${plan.minSeats} seats.` : `${plan.name} is for one person.`, 400)
    }
    const price = plan?.prices[interval]
    if (!price || !ctx.env.STRIPE_SECRET_KEY) return fail('Checkout is unavailable', 503)
    const entitlement = await readEntitlement(ctx.store, current.user.user_id, pricing)
    // A second subscription would bill for both.
    if (subscribed(entitlement.stripeSubscriptionId, entitlement.status)) {
      return json({ error: 'You have a plan already. Change it under Manage billing.', manage: true }, 409)
    }
    // What is linked stays and counts, so a plan must have room for all of it before Stripe is asked.
    const linked = (await ctx.store.factories(current.user.user_id)).length
    const limit = plan.quotas?.factories
    if (Number.isInteger(limit) && linked > limit) {
      const fits = item => item.checkout !== false
        && item.prices[interval]
        && (!Number.isInteger(item.quotas?.factories) || item.quotas.factories >= linked)
        && (body.value.seats === undefined || acceptsSeats(item, seats))
      return json({ error: 'plan_factory_limit', limit, linked, suggestion: pricing.plans.find(fits)?.id ?? null }, 409)
    }
    const { user_id } = current.user
    const buyAs = customer => stripeForm(ctx.fetcher, ctx.env.STRIPE_SECRET_KEY, '/v1/checkout/sessions', {
      mode: 'subscription',
      success_url: origin + '/account?checkout=success',
      cancel_url: origin + '/account?checkout=cancel',
      client_reference_id: user_id,
      customer,
      // Or the name and the address that somebody types there are missing on their invoices.
      customer_update: { name: 'auto', address: 'auto' },
      line_items: [{
        price, quantity: seats,
        adjustable_quantity: plan.perSeat ? { enabled: true, minimum: plan.minSeats, maximum: mostSeats } : undefined,
      }],
      metadata: { user_id, plan_id: plan.id, interval },
      subscription_data: { metadata: { user_id, plan_id: plan.id, interval } },
      // A retry of one request reuses one Checkout session: the key names who asks and the request, not what is bought.
    }, requestId === undefined ? undefined : { 'Idempotency-Key': 'checkout-' + sha256(JSON.stringify([user_id, requestId, customer])) })
    try {
      const customer = entitlement.stripeCustomerId || await customerOf(ctx, user_id)
      const session = await buyAs(customer).catch(async error => {
        if (error.code !== 'customer_missing') throw error
        return buyAs(await customerOf(ctx, user_id, customer))
      })
      if (typeof session.url !== 'string' || !session.url.startsWith('https://checkout.stripe.com/')) {
        return fail('Checkout is unavailable', 503)
      }
      return json({ url: session.url })
    } catch (error) {
      if (error?.code === 'idempotency_conflict') return fail('checkout_request_conflict', 409)
      return fail('Checkout is unavailable', 503)
    }
  }
}
export const POST = handler()
