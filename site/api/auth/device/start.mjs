import { codeHash, fail, json, origin, randomToken, userCode } from '../../../lib/cloud.mjs'
import { guard, runtime } from '../../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function POST(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/device/start', 'POST', ctx, { limit: 10, bucket: 'device-start' })
    if (blocked) return blocked
    const device = randomToken(32)
    let code = userCode()
    for (let i = 0; i < 5 && await ctx.store.deviceByUserCode(code, ctx.now()); i++) code = userCode()
    if (await ctx.store.deviceByUserCode(code, ctx.now())) return fail('Sign-in is unavailable', 503)
    const expiresIn = 600, interval = 5
    await ctx.store.createDevice({
      device_hash: codeHash('account', device), user_code: code, status: 'pending',
      expires_at: Math.floor(ctx.now() / 1000) + expiresIn,
    })
    return json({
      device_code: device, user_code: code, verification_uri: origin + '/account/device',
      verification_uri_complete: origin + '/account/device?user_code=' + code,
      expires_in: expiresIn, interval,
    })
  }
}
export const POST = handler()
