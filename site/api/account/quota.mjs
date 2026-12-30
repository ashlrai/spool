import { fail, json } from '../../lib/cloud.mjs'
import { checkQuota, currentSession, pricingOf } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/account/quota', 'GET', ctx)
    if (blocked) return blocked
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const name = new URL(request.url).searchParams.get('name')
    if (!name || !/^[a-z][a-z0-9_]{0,31}$/.test(name)) return fail('Invalid request', 400)
    const pricing = pricingOf({ env: ctx.env, pricing: options.pricing, read: options.read })
    const result = await checkQuota(ctx.store, current.user.user_id, name, pricing)
    return json(result, result.ok ? 200 : 403)
  }
}
export const GET = handler()
