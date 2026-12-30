/** Connect stores a sealed grant for the signed-in user. The token never leaves in a reply. */
import {randomBytes} from 'node:crypto'
import {currentSession} from '../../lib/account.mjs'
import {kmsKey, seal} from './grants.mjs'
import {accountStore, grantStore, resetAccounts, resetState} from './state.mjs'

const json = (body, status) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  },
})

export function resetStore() {
  resetAccounts()
  resetState()
}

export function putSession() {}

export async function sessionOf(request) {
  const store = accountStore()
  const secret = process.env.SESSION_SECRET
  if (!store || !secret) return null
  await store.ready()
  const current = await currentSession(request, store, Date.now(), secret)
  if (!current) return null
  const user = current.user
  return {id: user.user_id ?? user.id, login: user.login, name: user.name}
}

export async function grantsOf(userId) {
  const store = await grantStore()
  return store.grants(userId)
}

function hostsOf(body, provider) {
  if (Array.isArray(body.hosts) && body.hosts.length) return body.hosts
  return [provider + '.invalid']
}

export function handler() {
  return async function POST(request) {
    if (request.method !== 'POST') return json({error: 'Method not allowed'}, 405)
    const user = await sessionOf(request)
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
    const ciphertext = seal(key, {
      userId: user.id, grantId, scope,
      grant: {secret: token, hosts: hostsOf(body, provider)},
    })
    const store = await grantStore()
    await store.saveGrant({
      user_id: user.id, grant_id: grantId, ciphertext, scope,
      name: typeof body.name === 'string' && body.name.trim() ? body.name.trim() : provider,
      kind, provider,
    })
    return json({id: grantId, provider, stored: true}, 200)
  }
}

export const POST = handler()
