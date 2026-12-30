import {json, route} from './device.mjs'

export const POST = route('POST', async ({user, store, body}) => {
  if (!body.factory_id || !body.pool_sha256) return json({error: 'missing'}, 400)
  if (body.vault) return json({error: 'vault'}, 400)
  await store.addFactory({user_id: user.user_id, factory_id: body.factory_id, pool_sha256: body.pool_sha256})
  return json({linked: true, factory_id: body.factory_id})
})
