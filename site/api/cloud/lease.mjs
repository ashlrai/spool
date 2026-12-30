import {bearer, bodyOf, json, memory} from './device.mjs'
import {openStore} from '../../lib/store.mjs'

export async function handler(request) {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const body = await bodyOf(request)
  if (!body.factory_id || !Number.isInteger(body.epoch)) return json({error: 'missing'}, 400)
  if (process.env.VERCEL === '1' && process.env.DATABASE_URL) {
    const store = openStore()
    await store.ready()
    const current = await store.lease(who.user.id, body.factory_id)
    if (current && body.epoch <= Number(current.epoch)) return json({error: 'stale_epoch'}, 409)
    await store.saveLease({user_id: who.user.id, factory_id: body.factory_id, holder: who.user.id, epoch: body.epoch})
    return json({holder: who.user.id, epoch: body.epoch})
  }
  const current = memory().leases.get(body.factory_id)
  if (current && body.epoch <= current.epoch) return json({error: 'stale_epoch'}, 409)
  memory().leases.set(body.factory_id, {
    holder: who.user.id,
    epoch: body.epoch,
  })
  return json({holder: who.user.id, epoch: body.epoch})
}

export const POST = handler
