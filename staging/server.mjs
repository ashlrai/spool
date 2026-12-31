/** Source only. No listener, route registration, environment lookup or default transport. */
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { isIP } from 'node:net'
import { fail, json, oauthCookie, readJson, secretOk, sessionCookie } from '../site/lib/cloud.mjs'
import { staging } from '../site/lib/staging.mjs'
import { browserStore, exactRecord } from './store.mjs'

const html = readFileSync(new URL('./account.html', import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const hash = tag => {
  const source = html.split('<' + tag + '>')[1].split('</' + tag + '>')[0]
  return "'sha256-" + createHash('sha256').update(source).digest('base64') + "'"
}
const policy = [
  "default-src 'none'", "base-uri 'none'", "form-action 'none'", "frame-ancestors 'none'",
  "connect-src 'self'", 'script-src ' + hash('script'), 'style-src ' + hash('style'),
].join('; ')
const responseHeaders = {
  'Cache-Control': 'private, no-store', 'Vercel-CDN-Cache-Control': 'no-store',
  'Content-Security-Policy': policy, 'Referrer-Policy': 'no-referrer',
  'X-Frame-Options': 'DENY', 'X-Content-Type-Options': 'nosniff', 'X-Robots-Tag': 'noindex, nofollow',
  'Cross-Origin-Resource-Policy': 'same-origin', 'Cross-Origin-Opener-Policy': 'same-origin',
  'Permissions-Policy': 'camera=(), microphone=(), geolocation=(), payment=()',
}
const unavailable = () => fail('Preview unavailable', 503)
const missing = () => fail('Not found', 404)
const paths = new Map([
  ['/account', 'GET'], ['/api/account', 'GET'], ['/api/auth/session', 'GET'],
  ['/api/auth/github', 'GET'], ['/api/auth/callback', 'GET'], ['/api/auth/signout', 'POST'],
])
const settings = [
  'VERCEL_ENV', 'SPOOL_STAGING_ORIGIN', 'SPOOL_STAGING_PROJECT_ID', 'SPOOL_STAGING_GITHUB_ID',
  'SPOOL_STAGING_UNTIL', 'GITHUB_CLIENT_ID', 'GITHUB_CLIENT_SECRET', 'SESSION_SECRET',
]
const positive = text => /^[1-9]\d*$/.test(text) && Number.isSafeInteger(Number(text))

function invitation(env) {
  if (!exactRecord(env, settings) || !settings.every(key => typeof env[key] === 'string')) return null
  const { SPOOL_STAGING_ORIGIN: origin, SPOOL_STAGING_PROJECT_ID: projectId,
    SPOOL_STAGING_GITHUB_ID: githubId, SPOOL_STAGING_UNTIL: until } = env
  const url = new URL(origin)
  const host = url.hostname
  if (env.VERCEL_ENV !== 'preview' || !/^[a-zA-Z0-9_-]{1,128}$/.test(projectId)
    || url.protocol !== 'https:' || url.origin !== origin || url.port || host.length > 253
    || !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/.test(host)
    || /(^|\.)(spoolsf\.com|ashlr\.ai|localhost|local|internal)$/.test(host)
    || !positive(githubId) || !positive(until) || until.length > 10
    || !secretOk(env.SESSION_SECRET) || !/^[!-~]+$/.test(env.GITHUB_CLIENT_ID)
    || !/^[!-~]+$/.test(env.GITHUB_CLIENT_SECRET)) return null
  return Object.freeze({ origin, projectId, githubId, until: Number(until) })
}

// The adapter must independently verify protection and the original request before rewrites.
// A client-supplied Host or forwarding header can never supply this evidence.
function trusted(proof, request, scope, url) {
  return proof?.request === request && proof.protected === true && proof.environment === 'preview'
    && proof.projectId === scope.projectId && proof.deploymentOrigin === scope.origin
    && proof.origin === scope.origin && url.origin === scope.origin
    && proof.method === request.method && proof.target === url.pathname + url.search
    && request.url === scope.origin + proof.target
    && (!request.headers.has('host') || request.headers.get('host') === url.host)
    && typeof proof.clientIp === 'string' && !proof.clientIp.includes('%') && isIP(proof.clientIp) !== 0
}

function queryAllowed({ pathname, search, searchParams }) {
  if (pathname === '/account') return !search || /^\?error=(signin|csrf|canceled)$/.test(search)
  if (pathname !== '/api/auth/callback') return !search
  const keys = [...searchParams.keys()]
  return search.length <= 4096 && keys.length === new Set(keys).size
    && keys.every(key => ['state', 'code', 'error', 'error_description', 'error_uri'].includes(key))
    && !(searchParams.has('code') && searchParams.has('error'))
}

function browserHeaders(request, ip) {
  const headers = new Headers({ 'x-vercel-forwarded-for': ip })
  const cookies = new Map()
  for (const pair of (request.headers.get('cookie') ?? '').split(';')) {
    const [name, value, extra] = pair.trim().split('=')
    if (name !== sessionCookie && name !== oauthCookie) continue
    if (cookies.has(name) || extra !== undefined || !value || !/^[\w-]+$/.test(value)) return null
    cookies.set(name, name + '=' + value)
  }
  if (cookies.size) headers.set('cookie', [...cookies.values()].join('; '))
  return headers
}

async function dispatch(options, request) {
  const { env, store, fetcher, verifyIngress, now = Date.now } = options
  const scope = invitation(env)
  if (!scope || typeof verifyIngress !== 'function' || typeof fetcher !== 'function') return unavailable()
  const snapshot = Object.fromEntries(settings.map(key => [key, env[key]]))
  const clock = () => {
    // Make a lost configuration look expired to the wrapper too, including during session issuance.
    try {
      const ms = now()
      if (Number.isSafeInteger(ms) && ms > 0 && exactRecord(env, settings)
        && settings.every(key => env[key] === snapshot[key])) return ms
    } catch { /* A failed clock also ends the invitation. */ }
    return Number.MAX_SAFE_INTEGER
  }
  const active = () => clock() < scope.until * 1000
  const scoped = browserStore(store, scope, active)
  if (!scoped || !active()) return unavailable()

  const url = new URL(request.url)
  const proof = await verifyIngress(request)
  if (!trusted(proof, request, scope, url)) return missing()
  const method = paths.get(url.pathname)
  if (!method || !queryAllowed(url)) return missing()
  if (request.method !== method) return fail('Method not allowed', 405, { Allow: method })
  if (request.headers.has('authorization') || request.headers.has('proxy-authorization')) return fail('signed_out', 401)
  const origin = request.headers.get('origin')
  if ((origin !== null || method === 'POST') && origin !== scope.origin) return fail('Forbidden', 403)
  const headers = browserHeaders(request, proof.clientIp)
  if (!headers) return fail('Invalid request', 400)
  let body
  if (method === 'POST') {
    const parsed = await readJson(request)
    if (parsed.error) return fail('Invalid request', parsed.error)
    if (!exactRecord(parsed.value, ['csrf']) || typeof parsed.value.csrf !== 'string') return fail('Forbidden', 403)
    headers.set('origin', origin)
    headers.set('content-type', 'application/json')
    body = JSON.stringify(parsed.value)
  }

  await scoped.ready()
  if (url.pathname === '/account') {
    return new Response(html, { headers: { 'Content-Type': 'text/html; charset=utf-8' } })
  }
  const handle = staging({
    env: snapshot, now: clock, store: scoped,
    fetcher: (endpoint, init) => {
      const exchange = endpoint === 'https://github.com/login/oauth/access_token' && init.method === 'POST'
      const profile = endpoint === 'https://api.github.com/user' && (init.method ?? 'GET') === 'GET'
      if (url.pathname !== '/api/auth/callback' || !active() || !(exchange || profile)) throw new Error('Unavailable')
      return fetcher(endpoint, { ...init, redirect: 'error', credentials: 'omit' })
    },
  })
  let response = await handle(new Request(request.url, { method, headers, body }))
  if (response.ok && (url.pathname === '/api/account' || url.pathname === '/api/auth/session')) {
    const { user, csrf } = await response.json()
    if (!user?.login || typeof user.login !== 'string') return unavailable()
    const view = { user: { login: user.login }, until: scope.until }
    if (url.pathname === '/api/account') {
      if (!csrf || typeof csrf !== 'string') return unavailable()
      view.csrf = csrf
    }
    response = json(view)
  }
  return active() ? response : unavailable()
}

export function stagingServer(options = {}) {
  return async request => {
    let response
    try { response = await dispatch(options, request) } catch { response = unavailable() }
    for (const [name, value] of Object.entries(responseHeaders)) response.headers.set(name, value)
    return response
  }
}
