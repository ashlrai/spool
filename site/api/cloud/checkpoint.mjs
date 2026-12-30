import {bearer, bodyOf, json} from './device.mjs'
import {cloudStore, ownedFactory} from './state.mjs'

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
  const factoryId = body.factory_id
  if (!factoryId) return json({error: 'missing'}, 400)
  const store = await cloudStore()
  const factory = await ownedFactory(store, who.user.id, factoryId)
  if (!factory) return json({error: 'unlinked'}, 400)
  await store.saveCheckpoint({user_id: who.user.id, factory_id: factoryId, body: JSON.stringify(body)})
  return json({stored: true, factory_id: factoryId})
}

export const POST = handler
