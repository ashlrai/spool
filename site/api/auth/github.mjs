import { oauthCookie, origin, pkce, randomToken, redirect, seal, setCookie } from '../../lib/cloud.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/github', 'GET', ctx, { limit: 20, bucket: 'auth-github' })
    if (blocked) return blocked
    if (!ctx.env.GITHUB_CLIENT_ID || !ctx.env.GITHUB_CLIENT_SECRET) return redirect(origin + '/account?error=signin')
    const url = new URL(request.url)
    const asked = url.searchParams.get('next')
    const next = asked === '/account/device' || asked === '/cloud/device' ? asked : '/account'
    const state = randomToken(16)
    const { verifier, challenge } = pkce()
    const expires = Math.floor(ctx.now() / 1000) + 600
    await ctx.store.saveOauth({ state, verifier, next, expires_at: expires })
    const cookie = setCookie(oauthCookie, seal(ctx.env.SESSION_SECRET, { state, verifier, next }), 600)
    const authorize = new URL('https://github.com/login/oauth/authorize')
    authorize.searchParams.set('client_id', ctx.env.GITHUB_CLIENT_ID)
    authorize.searchParams.set('redirect_uri', origin + '/api/auth/callback')
    authorize.searchParams.set('scope', 'read:user')
    authorize.searchParams.set('state', state)
    authorize.searchParams.set('code_challenge', challenge)
    authorize.searchParams.set('code_challenge_method', 'S256')
    return redirect(authorize.toString(), { 'Set-Cookie': cookie })
  }
}
export const GET = handler()
