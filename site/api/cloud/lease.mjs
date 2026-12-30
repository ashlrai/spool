import {bearer, bodyOf, json} from './device.mjs'
import {cloudStore, ownedFactory} from './state.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  if (!body.factory_id || !Number.isInteger(body.epoch)) return json({error: 'missing'}, 400)
  const store = await cloudStore()
  const factory = await ownedFactory(store, who.user.id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  const row = {user_id: who.user.id, factory_id: body.factory_id, holder: who.user.id, epoch: body.epoch}
  if (!await store.takeLease(row)) return json({error: 'stale_epoch'}, 409)
  return json({holder: who.user.id, epoch: body.epoch})
}

export const POST = handler
