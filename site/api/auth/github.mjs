import { cookie, oauthCookie, pkce, randomToken, redirect, seal, setCookie, signIns } from '../../lib/cloud.mjs'
import { guard, runtime } from '../../lib/runtime.mjs'

const FALLBACK = '/account'
const ROOTS = ['/account', '/cloud/device', '/connect', '/pricing']
const MOST = 2000, ROUNDS = 3
const utf8 = new TextEncoder(), strictUtf8 = new TextDecoder('utf-8', { fatal: true })

/** Python's unquote(errors='strict'): percent bytes, then strict UTF-8. null when it fails. */
function unquote(text) {
  const bytes = []
  for (let i = 0; i < text.length; i++) {
    const hex = text[i] === '%' ? text.slice(i + 1, i + 3) : ''
    if (/^[0-9A-Fa-f]{2}$/.test(hex)) {
      bytes.push(parseInt(hex, 16))
      i += 2
      continue
    }
    const point = text.codePointAt(i)
    if (point > 0xffff) i++
    bytes.push(...utf8.encode(String.fromCodePoint(point)))
  }
  try { return strictUtf8.decode(new Uint8Array(bytes)) } catch { return null }
}

/** One reading of a path stays on this site: local() of adapters/signin_return_path.py. */
function local(path) {
  if (!path.startsWith('/') || path.startsWith('//') || path.includes('\\')) return false
  if (/\p{C}/u.test(path)) return false
  const parts = []
  for (const part of path.split(/[?#]/)[0].slice(1).split('/')) {
    if (part === '..') parts.pop()
    else if (part !== '.') parts.push(part)
  }
  return !(parts.length > 1 && parts[0] === '')
}

/** One reading names a page a person may return to: a root itself or a child under it. */
function allowed(path) {
  const before = path.split(/[?#]/)[0]
  if (!before.startsWith('/')) return false
  if (before.slice(1).split('/').some(part => part === '.' || part === '..')) return false
  return ROOTS.some(root => before === root || before.startsWith(root + '/'))
}

/** safe() of adapters/signin_return_path.py: the page that was asked for, or the account page. */
function returnPath(asked) {
  if (typeof asked !== 'string' || asked.length > MOST || /%(?![0-9A-Fa-f]{2})/.test(asked)) return FALLBACK
  let reading = asked
  for (let round = 0; round <= ROUNDS; round++) {
    if (!local(reading) || !allowed(reading)) return FALLBACK
    const decoded = unquote(reading)
    if (decoded === null) return FALLBACK
    if (decoded === reading) return asked
    reading = decoded
  }
  return FALLBACK
}

export function handler(options = {}) {
  return async function GET(request) {
    const ctx = runtime(options)
    const blocked = await guard(request, '/api/auth/github', 'GET', ctx, { limit: 20, bucket: 'auth-github' })
    if (blocked) return blocked
    const { origin } = ctx
    if (!ctx.env.GITHUB_CLIENT_ID || !ctx.env.GITHUB_CLIENT_SECRET) return redirect(origin + '/account?error=signin')
    const url = new URL(request.url)
    const next = ctx.staging ? FALLBACK : returnPath(url.searchParams.get('next'))
    const state = randomToken(16)
    const { verifier, challenge } = pkce()
    const expires = Math.floor(ctx.now() / 1000) + 600
    await ctx.store.saveOauth({ state, verifier, next, expires_at: expires })
    // Somebody can press Sign in on two pages, and both come back. A cookie has room for a few.
    const earlier = signIns(ctx.env.SESSION_SECRET, cookie(request, oauthCookie)).slice(0, 3)
    const kept = setCookie(oauthCookie, seal(ctx.env.SESSION_SECRET, { state, verifier, next, earlier }), 600)
    const authorize = new URL('https://github.com/login/oauth/authorize')
    authorize.searchParams.set('client_id', ctx.env.GITHUB_CLIENT_ID)
    authorize.searchParams.set('redirect_uri', origin + '/api/auth/callback')
    authorize.searchParams.set('scope', 'read:user')
    authorize.searchParams.set('state', state)
    authorize.searchParams.set('code_challenge', challenge)
    authorize.searchParams.set('code_challenge_method', 'S256')
    return redirect(authorize.toString(), { 'Set-Cookie': kept })
  }
}
export const GET = handler()
