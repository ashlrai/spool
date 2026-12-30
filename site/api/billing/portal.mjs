import { fail, json, origin, readJson } from '../../lib/cloud.mjs'
import { currentSession, pricingOf, readEntitlement, requireCsrf, subscribed } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'
import { stripeForm } from '../../lib/stripe.mjs'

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
    if (!['manage', 'payment_method', 'cancel'].includes(flow)) return fail('Invalid request', 400)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const { stripeCustomerId, stripeSubscriptionId, status } = await readEntitlement(ctx.store, current.user.user_id, pricing)
    const cancel = flow === 'cancel'
    if (cancel && !subscribed(stripeSubscriptionId, status)) return fail('No subscription to cancel', 409)
    if (!stripeCustomerId || !ctx.env.STRIPE_SECRET_KEY) return fail('Billing is unavailable', 503)
    const returnUrl = origin + '/account'
    try {
      const session = await stripeForm(ctx.fetcher, ctx.env.STRIPE_SECRET_KEY, '/v1/billing_portal/sessions', {
        customer: stripeCustomerId, return_url: returnUrl,
        flow_data: flow === 'manage' ? undefined : {
          type: cancel ? 'subscription_cancel' : 'payment_method_update',
          subscription_cancel: cancel ? { subscription: stripeSubscriptionId } : undefined,
          after_completion: { type: 'redirect', redirect: { return_url: returnUrl } },
        },
      })
      if (typeof session.url !== 'string' || !session.url.startsWith('https://billing.stripe.com/')) {
        return fail('Billing is unavailable', 503)
      }
      return json({ url: session.url })
    } catch { return fail('Billing is unavailable', 503) }
  }
}
export const POST = handler()
