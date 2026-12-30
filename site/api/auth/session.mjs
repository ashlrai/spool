import { fail, json } from '../../lib/cloud.mjs'
import { currentSession } from '../../lib/account.mjs'
import { planById } from '../../lib/pricing.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

function entitlementOf(row) {
  if (!row || !row.plan || !row.status || row.status === 'inactive' || row.status === 'none') {
    return { plan: '', status: 'none', until: 0, interval: '' }
  }
  const status = row.status === 'trialing' ? 'active' : row.status
  const interval = row.interval === 'year' || row.interval === 'month' ? row.interval : ''
  return { plan: row.plan, status, until: Number(row.until_at) || 0, interval }
}

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/session', 'GET', ctx, { limit: 30, bucket: 'auth-session' })
    if (blocked) return blocked
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('signed_out', 401)
    const params = new URL(request.url).searchParams
    const [plan, repeatedPlan] = params.getAll('plan')
    const [interval, repeatedInterval] = params.getAll('interval')
    if (repeatedPlan !== undefined) return fail('Invalid plan', 400)
    if (plan !== undefined) {
      if (!ctx.pricing) return fail('Pricing is unavailable', 503)
      if (!planById(ctx.pricing, plan)) return fail('Invalid plan', 400)
    }
    const badInterval = interval !== undefined
      && (plan === undefined || (interval !== 'month' && interval !== 'year'))
    if (repeatedInterval !== undefined || badInterval) return fail('Invalid interval', 400)
    const entitlement = entitlementOf(await ctx.store.entitlement(current.user.user_id))
    const body = {
      user: {
        id: current.user.user_id,
        github_id: Number(current.user.github_id),
        login: current.user.login,
        name: current.user.name,
      },
      entitlement,
    }
    if (plan !== undefined) {
      const confirmed = entitlement.plan === plan && entitlement.status === 'active'
        && (interval === undefined || entitlement.interval === interval)
      body.checkout = { plan, status: confirmed ? 'confirmed' : 'waiting', check_again: !confirmed }
      if (interval !== undefined) body.checkout.interval = interval
    }
    return json(body)
  }
}
export const GET = handler()
