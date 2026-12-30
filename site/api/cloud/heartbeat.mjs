import {bearer, bodyOf, json, memory} from './device.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  const factory = body.factory_id ?? [...memory().factories.values()].find(row => row.user_id === who.user.id)?.factory_id
  if (!factory) return json({error: 'unlinked'}, 400)
  memory().beats.set(factory, Date.now())
  return json({ok: true, factory_id: factory})
}
