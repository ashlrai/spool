import { fail, json } from '../lib/cloud.mjs'
import { checkQuota, currentSession, pricingOf, readEntitlement, subscribed } from '../lib/account.mjs'
import { guard, runtime } from '../lib/runtime.mjs'

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/account', 'GET', ctx)
    if (blocked) return blocked
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const entitlement = await readEntitlement(ctx.store, current.user.user_id, pricing)
    const factories = await ctx.store.factories(current.user.user_id)
    const quotas = {}
    const plan = pricing?.plans.find(item => item.id === entitlement.planId)
    if (plan) {
      for (const name of Object.keys(plan.quotas)) quotas[name] = await checkQuota(ctx.store, current.user.user_id, name, pricing)
    }
    return json({
      user: { login: current.user.login, name: current.user.name },
      csrf: current.session.csrf,
      plan: { id: entitlement.planId, name: entitlement.planName, status: entitlement.status, subscribed: subscribed(entitlement.stripeSubscriptionId, entitlement.status) },
      plans: (pricing?.plans ?? []).map(({ id, name, price, stripePriceId }) => ({ id, name, price, paid: Boolean(stripePriceId) })),
      factories: factories.map(({ factory_id }) => ({ id: factory_id, name: factory_id })),
      quotas,
    })
  }
}
export const GET = handler()
