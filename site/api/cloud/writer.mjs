/** Pass a signed-in factory's lease beat and checkpoint to the cloud lease. */
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

export const POST = route('POST', async ({user, store, body}) => {
  const factory = await ownedFactory(store, user.user_id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  const base = process.env.SPOOL_LEASE_URL
  const token = process.env.SPOOL_LEASE_TOKEN
  if (!base || !token) return json({error: 'unavailable'}, 503)
  const asked = {...body}
  delete asked.factory_id
  const reply = await fetch(base.replace(/\/$/, '') + '/lease/' + factory.factory_id, {
    method: 'POST',
    headers: {
      authorization: 'Bearer ' + token,
      'content-type': 'application/json',
      'user-agent': 'spool-cloud-lease',
    },
    body: JSON.stringify(asked),
  })
  const text = await reply.text()
  if (text.includes(token)) return json({error: 'unavailable'}, 503)
  let value
  try {
    value = JSON.parse(text)
  } catch {
    return json({error: 'unavailable'}, 503)
  }
  return json(value, reply.status)
})
