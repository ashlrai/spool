import {bearer, bodyOf, json, memory} from './device.mjs'
import {openStore} from '../../lib/store.mjs'

const allowed = new Set(['factory_id', 'jobs', 'receipts', 'runs', 'plans'])
const refused = ['vault', 'pairing', 'auth', 'config', 'push', 'chat']

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  for (const key of Object.keys(body)) {
    if (refused.includes(key) || !allowed.has(key)) return json({error: 'refused', key}, 400)
  }
  const factory = body.factory_id
  if (!factory) return json({error: 'missing'}, 400)
  if (process.env.VERCEL === '1' && process.env.DATABASE_URL) {
    const store = openStore()
    await store.ready()
    await store.saveCheckpoint({user_id: who.user.id, factory_id: factory, body: JSON.stringify(body)})
    return json({stored: true, factory_id: factory})
  }
  memory().checkpoints.set(factory, body)
  return json({stored: true, factory_id: factory})
}

export const POST = handler
