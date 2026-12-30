import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

export const POST = route('POST', async ({user, store, body}) => {
  const factory = await ownedFactory(store, user.user_id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  await store.beat(user.user_id, factory.factory_id)
  return json({ok: true, factory_id: factory.factory_id})
})
