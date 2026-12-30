import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

export const POST = route('POST', async ({user: {user_id}, store, body: {factory_id, epoch}}) => {
  if (!factory_id || !Number.isInteger(epoch)) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  if (!await store.takeLease({user_id, factory_id, holder: user_id, epoch})) return json({error: 'stale_epoch'}, 409)
  return json({holder: user_id, epoch})
})
