/** Connect stores a sealed grant for the signed-in user. The token never leaves in a reply. */
import {randomBytes} from 'node:crypto'
import {currentSession} from '../../lib/account.mjs'
import {answered} from './device.mjs'
import {Invalid, kmsKey, seal} from './grants.mjs'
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

function hostsOf(body, provider) {
  if (Array.isArray(body.hosts) && body.hosts.length) return body.hosts
  return [provider + '.invalid']
}

export function handler() {
  return request => answered(async () => {
    if (request.method !== 'POST') return json({error: 'Method not allowed'}, 405)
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
    const key = kmsKey()
    if (!key) return json({error: 'unavailable'}, 503)
    const kind = body.kind === 'computer' ? 'computer' : 'plan'
    const grantId = 'gr_' + randomBytes(12).toString('hex')
    const scope = kind + '.' + provider
    let ciphertext
    try {
      ciphertext = seal(key, {userId: user.user_id, grantId, scope, grant: {secret: token, hosts: hostsOf(body, provider)}})
    } catch (error) {
      if (error instanceof Invalid) return json({error: 'Invalid connect'}, 400)
      throw error
    }
    await store.saveGrant({
      user_id: user.user_id, grant_id: grantId, ciphertext, scope,
      name: typeof body.name === 'string' && body.name.trim() ? body.name.trim() : provider,
      kind, provider,
    })
    return json({id: grantId, provider, stored: true}, 200)
  })
}

export const POST = handler()
