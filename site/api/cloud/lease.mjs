import {bearer, bodyOf, json, memory} from './device.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  if (!body.factory_id || !Number.isInteger(body.epoch)) return json({error: 'missing'}, 400)
  const current = memory().leases.get(body.factory_id)
  if (current && body.epoch <= current.epoch) return json({error: 'stale_epoch'}, 409)
  memory().leases.set(body.factory_id, {
    holder: who.user.id,
    epoch: body.epoch,
  })
  return json({holder: who.user.id, epoch: body.epoch})
}
