import { fail, json } from '../../lib/cloud.mjs'
import { currentSession, pricingOf, readEntitlement } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/account/entitlements', 'GET', ctx)
    if (blocked) return blocked
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    return json(await readEntitlement(ctx.store, current.user.user_id, pricing))
  }
}
export const GET = handler()
