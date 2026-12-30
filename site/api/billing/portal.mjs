import { fail, json, origin, readJson } from '../../lib/cloud.mjs'
import { currentSession, pricingOf, readEntitlement, requireCsrf, subscribed } from '../../lib/account.mjs'
import { planByPrice } from '../../lib/pricing.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import { stripeForm } from '../../lib/stripe.mjs'
import bundled from '../../pricing.json' with { type: 'json' }

const mostSeats = 1000

async function stripeGet(fetcher, secret, path) {
  const response = await fetcher('https://api.stripe.com' + path, {
    method: 'GET',
    headers: { Authorization: 'Bearer ' + secret },
  })
  const data = await response.json().catch(() => null)
  if (!response.ok || !data || typeof data !== 'object') throw new Error('stripe')
  return data
}

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/billing/portal', 'POST', ctx, { browser: true, limit: 10, bucket: 'billing-portal' })
    if (blocked) return blocked
    const body = await readJson(request)
    if (body.error) return fail('Invalid request', body.error)
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const csrf = requireCsrf(request, current.session, body.value)
    if (csrf) return csrf
    const { flow = 'manage' } = body.value
    if (!['manage', 'payment_method', 'cancel', 'change_plan'].includes(flow)) return fail('Invalid request', 400)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const { stripeCustomerId, stripeSubscriptionId, status } = await readEntitlement(ctx.store, current.user.user_id, pricing)
    const cancel = flow === 'cancel'
    if ((cancel || flow === 'change_plan') && !subscribed(stripeSubscriptionId, status)) {
      return fail(cancel ? 'No subscription to cancel' : 'No subscription to change', 409)
    }
    if (!stripeCustomerId || !ctx.env.STRIPE_SECRET_KEY) return fail('Billing is unavailable', 503)
    const returnUrl = origin + '/account'
    let flowData
    if (flow === 'payment_method' || cancel) {
      flowData = {
        type: cancel ? 'subscription_cancel' : 'payment_method_update',
        subscription_cancel: cancel ? { subscription: stripeSubscriptionId } : undefined,
        after_completion: { type: 'redirect', redirect: { return_url: returnUrl } },
      }
    } else if (flow === 'change_plan') {
      // The price comes only from the server pricing config, never from the request.
      const plan = pricing?.plans.find(item => item.id === body.value.plan)
      const { interval, seats } = body.value
      if (plan?.checkout !== true || !['month', 'year'].includes(interval)) return fail('Invalid request', 400)
      if (seats !== undefined && (!Number.isInteger(seats) || seats < plan.minSeats || seats > (plan.perSeat ? mostSeats : 1))) {
        return fail(plan.perSeat ? `${plan.name} has at least ${plan.minSeats} seats.` : `${plan.name} is for one person.`, 400)
      }
      // The billing view of a plan may drop included: normalized plans keep it as quotas.factories.
      const limit = plan.included?.linked_repos ?? plan.quotas?.factories
        ?? bundled.plans.find(item => item.id === plan.id)?.included?.linked_repos
      if (Number.isInteger(limit)) {
        const linked = (await ctx.store.factories(current.user.user_id)).length
        if (linked > limit) return json({ error: 'plan_factory_limit', limit, linked }, 409)
      }
      const price = plan.prices[interval]
      if (!price) return fail('Billing is unavailable', 503)
      try {
        const subscription = await stripeGet(ctx.fetcher, ctx.env.STRIPE_SECRET_KEY, '/v1/subscriptions/' + encodeURIComponent(stripeSubscriptionId))
        const items = Array.isArray(subscription.items?.data) ? subscription.items.data : []
        const base = items.filter(item => typeof item?.id === 'string' && planByPrice(pricing, item.price?.id))
        if (base.length !== 1) return fail('The subscription cannot be identified', 409)
        flowData = {
          type: 'subscription_update_confirm',
          subscription_update_confirm: {
            subscription: stripeSubscriptionId,
            // Nobody loses a seat of the team because they did not say how many they have.
            items: [{ id: base[0].id, price, quantity: seats ?? (plan.perSeat ? Math.max(plan.minSeats, base[0].quantity || 0) : 1) }],
          },
          after_completion: { type: 'redirect', redirect: { return_url: returnUrl } },
        }
      } catch { return fail('Billing is unavailable', 503) }
    }
    try {
      const session = await stripeForm(ctx.fetcher, ctx.env.STRIPE_SECRET_KEY, '/v1/billing_portal/sessions', {
        customer: stripeCustomerId, return_url: returnUrl, flow_data: flowData,
      })
      if (typeof session.url !== 'string' || !session.url.startsWith('https://billing.stripe.com/')) {
        return fail('Billing is unavailable', 503)
      }
      return json({ url: session.url })
    } catch { return fail('Billing is unavailable', 503) }
  }
}
export const POST = handler()
