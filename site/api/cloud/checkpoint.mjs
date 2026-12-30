import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

/** Never a vault, a pairing, a key, a setting or a chat. */
const allowed = new Set(['factory_id', 'jobs', 'receipts', 'runs', 'plans'])

/** For the standby that takes over, or the computer that comes back. */
export const GET = route('GET', async ({user: {user_id}, store, query}) => {
  const factory_id = query.get('factory_id')
  if (!factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  const row = await store.checkpointOf(user_id, factory_id)
  return row ? json(JSON.parse(row.body)) : json({error: 'missing'}, 404)
})

export const POST = route('POST', async ({user: {user_id}, store, body}) => {
  const key = Object.keys(body).find(key => !allowed.has(key))
  if (key) return json({error: 'refused', key}, 400)
  const {factory_id} = body
  if (!factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  await store.saveCheckpoint({user_id, factory_id, body: JSON.stringify(body)})
  return json({stored: true, factory_id})
})
