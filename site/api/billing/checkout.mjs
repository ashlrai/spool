import { fail, json, origin, readJson } from '../../lib/cloud.mjs'
import { currentSession, pricingOf, readEntitlement, requireCsrf } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import { stripeForm } from '../../lib/stripe.mjs'

/** What Stripe calls a subscription that is over. All others still bill, or will again. */
const over = new Set(['canceled', 'incomplete_expired', 'inactive'])
const mostSeats = 1000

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
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const planId = typeof body.value.plan === 'string' ? body.value.plan : ''
    const plan = pricing?.plans.find(item => item.id === planId)
    const { interval = 'month', seats = plan?.minSeats } = body.value
    if (plan?.checkout === false || !['month', 'year'].includes(interval)) return fail('Invalid request', 400)
    if (plan && (!Number.isInteger(seats) || seats < plan.minSeats || seats > (plan.perSeat ? mostSeats : 1))) {
      return fail(plan.perSeat ? `${plan.name} has at least ${plan.minSeats} seats.` : `${plan.name} is for one person.`, 400)
    }
    const price = plan?.prices[interval]
    if (!price || !ctx.env.STRIPE_SECRET_KEY) return fail('Checkout is unavailable', 503)
    const entitlement = await readEntitlement(ctx.store, current.user.user_id, pricing)
    // A second subscription would bill for both.
    if (entitlement.stripeSubscriptionId && !over.has(entitlement.status)) {
      return json({ error: 'You have a plan already. Change it under Manage billing.', manage: true }, 409)
    }
    try {
      const session = await stripeForm(ctx.fetcher, ctx.env.STRIPE_SECRET_KEY, '/v1/checkout/sessions', {
        mode: 'subscription',
        success_url: origin + '/account?checkout=success',
        cancel_url: origin + '/account?checkout=cancel',
        client_reference_id: current.user.user_id,
        customer: entitlement.stripeCustomerId || undefined,
        line_items: [{
          price, quantity: seats,
          adjustable_quantity: plan.perSeat ? { enabled: true, minimum: plan.minSeats, maximum: mostSeats } : undefined,
        }],
        metadata: { user_id: current.user.user_id, plan_id: plan.id },
        subscription_data: { metadata: { user_id: current.user.user_id, plan_id: plan.id } },
      })
      if (typeof session.url !== 'string' || !session.url.startsWith('https://checkout.stripe.com/')) {
        return fail('Checkout is unavailable', 503)
      }
      return json({ url: session.url })
    } catch { return fail('Checkout is unavailable', 503) }
  }
}
export const POST = handler()
