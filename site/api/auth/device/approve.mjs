import { fail, json, readJson } from '../../../lib/cloud.mjs'
import { currentSession, requireCsrf } from '../../../lib/account.mjs'
import { guard, runtime } from '../../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/device/approve', 'POST', ctx, { browser: true, limit: 20, bucket: 'device-approve' })
    if (blocked) return blocked
    const body = await readJson(request)
    if (body.error) return fail('Invalid request', body.error)
    const current = await currentSession(request, ctx.store, ctx.now(), ctx.env.SESSION_SECRET)
    if (!current) return fail('Sign in required', 401)
    const csrf = requireCsrf(request, current.session, body.value)
    if (csrf) return csrf
    const entered = typeof body.value.user_code === 'string' ? body.value.user_code.trim() : ''
    const grouped = /^([^\s-]{4})[- ]([^\s-]{4})$/.exec(entered)
    const code = (grouped ? grouped[1] + grouped[2] : entered).toUpperCase()
    const row = code ? await ctx.store.deviceByUserCode(code, ctx.now()) : null
    if (!row || row.status !== 'pending') return fail('That code is not waiting', 400)
    const ok = await ctx.store.approveDevice(row.device_hash, current.user.user_id)
    return ok ? json({ ok: true }) : fail('That code is not waiting', 400)
  }
}
export const POST = handler()
