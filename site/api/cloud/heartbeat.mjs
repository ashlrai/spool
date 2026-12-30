import {bearer, bodyOf, json, memory} from './device.mjs'
import {openStore} from '../../lib/store.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  if (process.env.VERCEL === '1' && process.env.DATABASE_URL) {
    const store = openStore()
    await store.ready()
    const factories = await store.factories(who.user.id)
    const factory = body.factory_id ?? factories[0]?.factory_id
    if (!factory) return json({error: 'unlinked'}, 400)
    await store.beat(who.user.id, factory)
    return json({ok: true, factory_id: factory})
  }
  const factory = body.factory_id ?? [...memory().factories.values()].find(row => row.user_id === who.user.id)?.factory_id
  if (!factory) return json({error: 'unlinked'}, 400)
  memory().beats.set(factory, Date.now())
  return json({ok: true, factory_id: factory})
}

export const POST = handler
