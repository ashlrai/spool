/** End what the cloud has of one factory. Its computer can ask, and so can its owner on the web, who may not have that computer any more. */
import {answered, bodyOf, json, whoever} from './device.mjs'
import {cloudStore, ownedFactory} from './state.mjs'
import {forget} from './writer.mjs'

export const POST = request => answered(async () => {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const store = await cloudStore()
  const user = await whoever(request, store)
  if (!user) return json({error: 'signed_out'}, 401)
  const {factory_id} = await bodyOf(request)
  if (typeof factory_id !== 'string' || !factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user.user_id, factory_id)) return json({error: 'unlinked'}, 404)
  // As long as it is linked, its owner can say it again. A lease that is older than this answers 400, because it
  // cannot delete yet, and nobody has to stay linked for that.
  if (![200, 400].includes(await forget(factory_id))) return json({error: 'still_kept'}, 503)
  await store.dropFactory(user.user_id, factory_id)
  // Its computer can have sent something right in between. Nothing more comes from now on.
  await forget(factory_id)
  return json({unlinked: true, factory_id})
})
