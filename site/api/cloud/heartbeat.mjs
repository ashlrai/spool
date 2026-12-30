import {bearer, bodyOf, json} from './device.mjs'
import {cloudStore, ownedFactory} from './state.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  const store = await cloudStore()
  const factory = await ownedFactory(store, who.user.id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  await store.beat(who.user.id, factory.factory_id)
  return json({ok: true, factory_id: factory.factory_id})
}

export const POST = handler
