import {json, route} from './device.mjs'

/** An ID is a part of an address, where its lease is, so it is one plain word. */
const plain = /^[A-Za-z0-9_-]{1,128}$/

export const POST = route('POST', async ({user, store, body}) => {
  if (!body.factory_id || !body.pool_sha256) return json({error: 'missing'}, 400)
  if (typeof body.factory_id !== 'string' || !plain.test(body.factory_id)) return json({error: 'factory_id'}, 400)
  if (body.vault) return json({error: 'vault'}, 400)
  const mine = await store.addFactory({user_id: user.user_id, factory_id: body.factory_id, pool_sha256: body.pool_sha256})
  if (!mine) return json({error: 'taken'}, 409)
  return json({linked: true, factory_id: body.factory_id})
})
