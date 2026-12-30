/** Connect stores a sealed grant for the signed-in user. The token never leaves in a reply. */
import {randomBytes} from 'node:crypto'
import {currentSession} from '../../lib/account.mjs'
import {equal, sha256} from '../../lib/cloud.mjs'
import {answered} from './device.mjs'
import {Invalid, grantShape, kmsKey, open, seal} from './grants.mjs'
import {cloudStore} from './state.mjs'

const json = (body, status) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  },
})

/** Who is signed in on the web, and the store that says so. */
export async function signedIn(request) {
  const store = await cloudStore()
  const current = await currentSession(request, store, Date.now(), process.env.SESSION_SECRET ?? '')
  return {store, user: current?.user ?? null}
}

const MOST_GRANTS = 50
const MOST_NAME = 80

/** The name to show, the provider's when none is given, or null when it cannot be shown. */
function nameOf(body, provider) {
  if (body.name === undefined) return provider
  if (typeof body.name !== 'string') return null
  const name = body.name.trim()
  if (!name) return provider
  if ([...name].length > MOST_NAME || /[\u0000-\u001f\u007f]/.test(body.name)) return null
  return name
}

function hostsOf(body, provider) {
  if (Array.isArray(body.hosts) && body.hosts.length) return body.hosts
  return [provider + '.invalid']
}

export function handler() {
  return request => answered(async () => {
    if (request.method !== 'POST') return json({error: 'Method not allowed'}, 405)
    const origin = request.headers.get('origin')
    if (origin !== null && origin !== new URL(request.url).origin) return json({error: 'Forbidden'}, 403)
    const {store, user} = await signedIn(request)
    if (!user) return json({error: 'signed_out'}, 401)
    let body
    try {
      body = await request.json()
    } catch {
      return json({error: 'Invalid connect'}, 400)
    }
    const provider = typeof body?.provider === 'string' ? body.provider.trim() : ''
    if (!/^[a-z][a-z0-9_-]{0,31}$/.test(provider)) return json({error: 'Invalid connect'}, 400)
    if (body.oauth === true) {
      return json({provider, authorize: `https://spoolsf.com/connect?provider=${provider}`}, 200)
    }
    const token = typeof body?.token === 'string' ? body.token : ''
    if (!token) return json({error: 'Invalid connect'}, 400)
    const name = nameOf(body, provider)
    if (name === null) return json({error: 'Invalid connect'}, 400)
    const key = kmsKey()
    if (!key) return json({error: 'unavailable'}, 503)
    const kind = body.kind === 'computer' ? 'computer' : 'plan'
    const grantId = 'gr_' + randomBytes(12).toString('hex')
    const scope = kind + '.' + provider
    let grant, ciphertext
    try {
      grant = grantShape({secret: token, hosts: hostsOf(body, provider)})
      ciphertext = seal(key, {userId: user.user_id, grantId, scope, grant})
    } catch (error) {
      if (error instanceof Invalid) return json({error: 'Invalid connect'}, 400)
      throw error
    }
    const wanted = sha256(grant.secret)
    const stored = await store.grants(user.user_id)
    for (const row of stored) {
      if (row.scope !== scope) continue
      let prior
      try {
        prior = open(key, {userId: user.user_id, grantId: row.grant_id, scope: row.scope, ciphertext: row.ciphertext})
      } catch { continue }
      const seen = new Set(prior.hosts)
      if (seen.size === grant.hosts.length && grant.hosts.every(host => seen.has(host)) && equal(wanted, sha256(prior.secret))) {
        return json({id: row.grant_id, provider, stored: true, duplicate: true}, 200)
      }
    }
    if (stored.length >= MOST_GRANTS) return json({error: 'connection_limit', limit: MOST_GRANTS}, 409)
    await store.saveGrant({
      user_id: user.user_id, grant_id: grantId, ciphertext, scope,
      name, kind, provider,
    })
    return json({id: grantId, provider, stored: true}, 200)
  })
}

export const POST = handler()
