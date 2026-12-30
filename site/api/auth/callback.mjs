import {
  clearCookie, cookie, oauthCookie, open, origin, randomToken, redirect, sessionCookie, setCookie, sha256,
} from '../../lib/cloud.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

async function githubUser(fetcher, token) {
  const response = await fetcher('https://api.github.com/user', {
    headers: { Authorization: 'Bearer ' + token, Accept: 'application/vnd.github+json', 'User-Agent': 'spool-cloud' },
  })
  if (!response.ok) return null
  const body = await response.json()
  if (!body || typeof body.id !== 'number' || typeof body.login !== 'string') return null
  return { github_id: String(body.id), login: body.login, name: typeof body.name === 'string' ? body.name : body.login }
}

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/callback', 'GET', ctx, { limit: 20, bucket: 'auth-callback' })
    if (blocked) return blocked
    const url = new URL(request.url)
    const code = url.searchParams.get('code'), state = url.searchParams.get('state')
    const sealed = cookie(request, oauthCookie)
    const saved = sealed ? open(ctx.env.SESSION_SECRET, sealed) : null
    const stored = state ? await ctx.store.takeOauth(state, ctx.now()) : null
    const matched = state && saved && saved.state === state && stored && stored.verifier === saved.verifier
    if (url.searchParams.get('error') === 'access_denied' && matched) {
      return redirect(origin + '/account?error=canceled', { 'Set-Cookie': clearCookie(oauthCookie) })
    }
    if (!code || !matched) {
      return redirect(origin + '/account?error=csrf', { 'Set-Cookie': clearCookie(oauthCookie) })
    }
    if (!ctx.env.GITHUB_CLIENT_ID || !ctx.env.GITHUB_CLIENT_SECRET) {
      return redirect(origin + '/account?error=signin', { 'Set-Cookie': clearCookie(oauthCookie) })
    }
    try {
      const tokenResponse = await ctx.fetcher('https://github.com/login/oauth/access_token', {
        method: 'POST',
        headers: { Accept: 'application/json', 'Content-Type': 'application/json' },
        body: JSON.stringify({
          client_id: ctx.env.GITHUB_CLIENT_ID, client_secret: ctx.env.GITHUB_CLIENT_SECRET,
          code, redirect_uri: origin + '/api/auth/callback', code_verifier: stored.verifier,
        }),
      })
      const tokenBody = await tokenResponse.json()
      const profile = tokenBody?.access_token ? await githubUser(ctx.fetcher, tokenBody.access_token) : null
      if (!profile) return redirect(origin + '/account?error=signin', { 'Set-Cookie': clearCookie(oauthCookie) })
      const existing = await ctx.store.userByGithub(profile.github_id)
      const user = await ctx.store.upsertUser({ user_id: existing?.user_id ?? ('usr_' + randomToken(16)), ...profile })
      const token = randomToken(32)
      const sessionHash = sha256(token)
      const maxAge = 14 * 24 * 3600
      await ctx.store.createSession({
        session_hash: sessionHash, user_id: user.user_id,
        expires_at: Math.floor(ctx.now() / 1000) + maxAge,
      })
      const previous = cookie(request, sessionCookie)
      if (previous && sha256(previous) !== sessionHash) {
        try {
          await ctx.store.deleteSession(sha256(previous))
        } catch {
          try { await ctx.store.deleteSession(sessionHash) } catch {}
          return redirect(origin + '/account?error=signin', { 'Set-Cookie': clearCookie(oauthCookie) })
        }
      }
      const headers = new Headers({ Location: origin + stored.next, 'Cache-Control': 'no-store' })
      headers.append('Set-Cookie', setCookie(sessionCookie, token, maxAge))
      headers.append('Set-Cookie', clearCookie(oauthCookie))
      return new Response(null, { status: 303, headers })
    } catch {
      return redirect(origin + '/account?error=signin', { 'Set-Cookie': clearCookie(oauthCookie) })
    }
  }
}
export const GET = handler()
