import {bearer, bodyOf, json} from './device.mjs'
import {cloudStore} from './state.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  if (!body.factory_id || !body.pool_sha256) return json({error: 'missing'}, 400)
  if (body.vault) return json({error: 'vault'}, 400)
  const store = await cloudStore()
  await store.addFactory({user_id: who.user.id, factory_id: body.factory_id, pool_sha256: body.pool_sha256})
  return json({linked: true, factory_id: body.factory_id})
}

export const POST = handler
