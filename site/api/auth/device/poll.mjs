import { codeHash, fail, json, randomToken, readJson, sha256 } from '../../../lib/cloud.mjs'
import { guard, runtime } from '../../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/device/poll', 'POST', ctx, { limit: 30, bucket: 'device-poll' })
    if (blocked) return blocked
    const body = await readJson(request)
    if (body.error) return fail('Invalid request', body.error)
    const device = typeof body.value.device_code === 'string' ? body.value.device_code : ''
    if (!device) return fail('Invalid request', 400)
    const row = await ctx.store.deviceByHash(codeHash('account', device), ctx.now())
    if (!row) return json({ error: 'expired_token' }, 400)
    if (row.status === 'pending') {
      const windowStart = Math.floor(ctx.now() / 5000) * 5000
      const polls = await ctx.store.hitLimit(`auth-device-pending:${row.device_hash}`, windowStart)
      if (polls > 1) return json({ error: 'slow_down', interval: 5 }, 429, { 'Retry-After': '5' })
      return json({ error: 'authorization_pending' }, 400)
    }
    if (row.status !== 'approved' || !row.user_id) return json({ error: 'expired_token' }, 400)
    const taken = await ctx.store.consumeDevice(row.device_hash)
    if (!taken) return json({ error: 'expired_token' }, 400)
    const token = randomToken(32)
    const maxAge = 14 * 24 * 3600
    await ctx.store.createSession({
      session_hash: sha256(token), user_id: taken.user_id,
      expires_at: Math.floor(ctx.now() / 1000) + maxAge,
    })
    return json({ token, token_type: 'Bearer', expires_in: maxAge })
  }
}
export const POST = handler()
