/** Per-request wiring. Handlers keep no session or rate-limit memory of their own. */
import { clientIp, fail, hostOk, origin, secretOk } from './cloud.mjs'
import { limited } from './account.mjs'
import { loadPricing } from './pricing.mjs'
import { openStore } from './store.mjs'

export function runtime(options = {}) {
  const env = options.env ?? process.env
  const now = options.now ?? Date.now
  const fetcher = options.fetcher ?? fetch
  return {
    env, now, fetcher,
    origin: options.staging?.origin ?? origin, staging: options.staging,
    store: openStore({ env, fetcher, store: options.store }),
    pricing: loadPricing({ env, pricing: options.pricing, read: options.read }),
  }
}

export function configured(env, keys) {
  if (env.SPOOL_TEST_STORE === 'memory' || env.VERCEL === '1') {
    return keys.every(key => key === 'SESSION_SECRET' ? secretOk(env[key]) : typeof env[key] === 'string' && env[key])
  }
  return keys.every(key => key === 'SESSION_SECRET' ? secretOk(env[key]) : typeof env[key] === 'string' && env[key])
}

export async function guard(request, path, method, ctx, { browser = false, limit, bucket } = {}) {
  if (request.method !== method) return fail('Method not allowed', 405, { Allow: method })
  if (!hostOk(request, path, ctx.origin)) return fail('Not found', 404)
  if (!ctx.store) return fail('Sign-in is unavailable', 503)
  if (!secretOk(ctx.env.SESSION_SECRET)) return fail('Sign-in is unavailable', 503)
  try { await ctx.store.ready() } catch (error) {
    // For whoever runs the site, in the log of the function. A code names no address and no password.
    console.error('The account store does not answer:', error.code ?? 'no reason given')
    return fail('Sign-in is unavailable', 503)
  }
  if (limit) {
    const ip = clientIp(request) || (ctx.env.SPOOL_TEST_STORE === 'memory' ? 'test' : null)
    if (!ip) return fail('Sign-in is unavailable', 503)
    const now = ctx.now()
    if (await limited(ctx.store, `${bucket}:${ip}`, limit, now)) {
      const until = Math.floor(now / 60_000) * 60_000 + 60_000
      const retryAfter = Math.min(60, Math.max(1, Math.ceil((until - now) / 1000)))
      return fail('Please wait before retrying.', 429, { 'Retry-After': String(retryAfter) })
    }
  }
  if (browser && request.headers.get('origin') !== ctx.origin) return fail('Forbidden', 403)
  return null
}
