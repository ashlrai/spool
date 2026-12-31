import {
  clearCookie, cookie, oauthCookie, origin, randomToken, redirect, seal, sessionCookie, setCookie, sha256, signIns,
} from '../../lib/cloud.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

async function githubUser(fetcher, token, signal) {
  const response = await fetcher('https://api.github.com/user', {
    signal,
    headers: { Authorization: 'Bearer ' + token, Accept: 'application/vnd.github+json', 'User-Agent': 'spool-cloud' },
  })
  if (!response.ok) return null
  const body = await response.json()
  if (!body || typeof body.id !== 'number' || typeof body.login !== 'string') return null
  return { github_id: String(body.id), login: body.login, name: typeof body.name === 'string' ? body.name : body.login }
}

/** Both requests to GitHub share one deadline, response bodies included. An answer that
 * comes after it counts for nothing, so a fetcher that never settles cannot hold the callback. */
async function deadline(ms, work) {
  const controller = new AbortController()
  let timer
  try {
    return await Promise.race([
      Promise.resolve().then(() => work(controller.signal)),
      new Promise((_, reject) => {
        timer = setTimeout(() => { controller.abort(); reject(new Error('timeout')) }, ms)
      }),
    ])
  } finally {
    clearTimeout(timer)
    controller.abort()
  }
}

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/callback', 'GET', ctx, { limit: 20, bucket: 'auth-callback' })
    if (blocked) return blocked
    const url = new URL(request.url)
    const code = url.searchParams.get('code'), state = url.searchParams.get('state')
    const all = signIns(ctx.env.SESSION_SECRET, cookie(request, oauthCookie))
    const saved = all.find(one => one.state === state)
    const stored = state ? await ctx.store.takeOauth(state, ctx.now()) : null
    const matched = saved && stored && stored.verifier === saved.verifier
    // The other sign-ins of this browser go on.
    const [newest, ...earlier] = all.filter(one => one !== saved)
    const over = { 'Set-Cookie': newest
      ? setCookie(oauthCookie, seal(ctx.env.SESSION_SECRET, { ...newest, earlier }), 600) : clearCookie(oauthCookie) }
    if (url.searchParams.get('error') === 'access_denied' && matched) {
      return redirect(origin + '/account?error=canceled', over)
    }
    if (!code || !matched) {
      return redirect(origin + '/account?error=csrf', over)
    }
    if (!ctx.env.GITHUB_CLIENT_ID || !ctx.env.GITHUB_CLIENT_SECRET) {
      return redirect(origin + '/account?error=signin', over)
    }
    try {
      const profile = await deadline(6000, async signal => {
        const tokenResponse = await ctx.fetcher('https://github.com/login/oauth/access_token', {
          method: 'POST',
          headers: { Accept: 'application/json', 'Content-Type': 'application/json' },
          signal,
          body: JSON.stringify({
            client_id: ctx.env.GITHUB_CLIENT_ID, client_secret: ctx.env.GITHUB_CLIENT_SECRET,
            code, redirect_uri: origin + '/api/auth/callback', code_verifier: stored.verifier,
          }),
        })
        const tokenBody = await tokenResponse.json()
        return tokenBody?.access_token ? await githubUser(ctx.fetcher, tokenBody.access_token, signal) : null
      })
      if (!profile) return redirect(origin + '/account?error=signin', over)
      const existing = await ctx.store.userByGithub(profile.github_id)
      const user = existing && existing.login === profile.login && existing.name === profile.name
        ? existing
        : await ctx.store.upsertUser({ user_id: existing?.user_id ?? ('usr_' + randomToken(16)), ...profile })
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
          return redirect(origin + '/account?error=signin', over)
        }
      }
      const headers = new Headers({ Location: origin + stored.next, 'Cache-Control': 'no-store' })
      headers.append('Set-Cookie', setCookie(sessionCookie, token, maxAge))
      headers.append('Set-Cookie', over['Set-Cookie'])
      return new Response(null, { status: 303, headers })
    } catch {
      return redirect(origin + '/account?error=signin', over)
    }
  }
}
export const GET = handler()
