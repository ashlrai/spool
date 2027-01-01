import { clearCookie, fail, json, readJson, sessionCookie } from '../../lib/cloud.mjs'
import { currentSession, requireCsrf } from '../../lib/account.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/signout', 'POST', ctx, { browser: true, limit: 20, bucket: 'auth-signout' })
    if (blocked) return blocked
    const body = await readJson(request)
    if (body.error) return fail('Invalid request', body.error)
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const csrf = requireCsrf(request, current.session, body.value)
    if (csrf) return csrf
    // Somebody can have lost the computer that is still signed in.
    if (body.value.everywhere === true) await ctx.store.signOutAll(current.user.user_id)
    else await ctx.store.deleteSession(current.session.session_hash)
    return json({ ok: true }, 200, { 'Set-Cookie': clearCookie(sessionCookie) })
  }
}
export const POST = handler()
