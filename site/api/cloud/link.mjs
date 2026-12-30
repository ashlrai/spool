import {bearer, bodyOf, json, memory} from './device.mjs'
import {openStore} from '../../lib/store.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  if (!body.factory_id || !body.pool_sha256) return json({error: 'missing'}, 400)
  if (body.vault) return json({error: 'vault'}, 400)
  if (process.env.VERCEL === '1' && process.env.DATABASE_URL) {
    const store = openStore()
    await store.ready()
    await store.addFactory({user_id: who.user.id, factory_id: body.factory_id, pool_sha256: body.pool_sha256})
    return json({linked: true, factory_id: body.factory_id})
  }
  memory().factories.set(body.factory_id, {
    user_id: who.user.id,
    factory_id: body.factory_id,
    pool_sha256: body.pool_sha256,
  })
  return json({linked: true, factory_id: body.factory_id})
}

export const POST = handler
