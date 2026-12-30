/** Pass a signed-in factory's lease beat and checkpoint to the cloud lease. */
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

const DEADLINE = 8000

export const POST = route('POST', async ({user, store, body}) => {
  const factory = await ownedFactory(store, user.user_id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  const base = process.env.SPOOL_LEASE_URL
  const token = process.env.SPOOL_LEASE_TOKEN
  if (!base || !token) return json({error: 'unavailable'}, 503)
  const asked = {...body}
  delete asked.factory_id
  // Below the ten seconds of this route, so that it can still say what went wrong.
  const signal = AbortSignal.timeout(DEADLINE)
  const send = () => fetch(base.replace(/\/$/, '') + '/lease/' + encodeURIComponent(factory.factory_id), {
    method: 'POST',
    headers: {
      authorization: 'Bearer ' + token,
      'content-type': 'application/json',
      'user-agent': 'spool-cloud-lease',
    },
    body: JSON.stringify(asked),
    signal,
  })
  const lost = () => signal.aborted ? json({error: 'lease_timeout'}, 504) : json({error: 'unavailable'}, 503)
  let reply, text
  try {
    reply = await send()
  } catch (error) {
    // Other operations are not sent again: the lease may have acted on them already.
    if (signal.aborted || body.op !== 'status' || !(error instanceof TypeError)) return lost()
    reply = await send().catch(() => null)
    if (!reply) return lost()
  }
  try {
    text = await reply.text()
  } catch {
    return lost()
  }
  if (text.includes(token)) return json({error: 'unavailable'}, 503)
  let value
  try {
    value = JSON.parse(text)
  } catch {
    return json({error: 'unavailable'}, 503)
  }
  return json(value, reply.status)
})
