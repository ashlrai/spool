/** Take back one connection. The key that somebody gave for it is gone from the store then. */
import {answered, bodyOf, json, person} from '../device.mjs'
import {cloudStore} from '../state.mjs'

export const POST = request => answered(async () => {
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  const store = await cloudStore()
  const user = await person(request, store)
  if (!user) return json({error: 'signed_out'}, 401)
  const {id} = await bodyOf(request)
  if (typeof id !== 'string' || !id) return json({error: 'missing'}, 400)
  if (!await store.dropGrant(user.user_id, id)) return json({error: 'unknown_connection'}, 404)
  return json({revoked: true, id})
})
