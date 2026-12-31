/** Set the most that a month may cost on top of the plan. */
import { currentSession, requireCsrf } from '../../lib/account.mjs'
import { fail, json, readJson } from '../../lib/cloud.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

/** In dollars. More than that is a slip of the finger. */
const MOST = 100_000

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/billing/cap', 'POST', ctx, { browser: true, limit: 20, bucket: 'cap' })
    if (blocked) return blocked
    const body = await readJson(request)
    if (body.error) return fail('Invalid request', body.error)
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const csrf = requireCsrf(request, current.session, body.value)
    if (csrf) return csrf
    // Null goes back to what the plan has by itself.
    const { cap_usd } = body.value
    if (cap_usd !== null && !(Number.isInteger(cap_usd) && cap_usd >= 0 && cap_usd <= MOST)) return fail('Name whole dollars', 400)
    const { user_id } = current.user
    if ((await ctx.store.entitlement(user_id))?.plan === 'enterprise') return fail('Your contract sets this limit', 409)
    await ctx.store.saveCap(user_id, cap_usd === null ? null : cap_usd * 100)
    return json({ ok: true })
  }
}
export const POST = handler()
