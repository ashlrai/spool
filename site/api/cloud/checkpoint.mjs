import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

/** Never a vault, a pairing, a key, a setting or a chat. */
const allowed = new Set(['factory_id', 'jobs', 'receipts', 'runs', 'plans'])

export const POST = route('POST', async ({user: {user_id}, store, body}) => {
  const key = Object.keys(body).find(key => !allowed.has(key))
  if (key) return json({error: 'refused', key}, 400)
  const {factory_id} = body
  if (!factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  await store.saveCheckpoint({user_id, factory_id, body: JSON.stringify(body)})
  return json({stored: true, factory_id})
})
