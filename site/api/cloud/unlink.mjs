/** End what the cloud has of one factory. Its computer can ask, and so can its owner on the web, who may not have that computer any more. */
import {answered, bodyOf, json, whoever} from './device.mjs'
import {cloudStore} from './state.mjs'

export const POST = request => answered(async () => {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const store = await cloudStore()
  const user = await whoever(request, store)
  if (!user) return json({error: 'signed_out'}, 401)
  const {factory_id} = await bodyOf(request)
  if (typeof factory_id !== 'string' || !factory_id) return json({error: 'missing'}, 400)
  if (!await store.dropFactory(user.user_id, factory_id)) return json({error: 'unlinked'}, 404)
  return json({unlinked: true, factory_id})
})
