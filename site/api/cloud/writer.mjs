/** Pass a signed-in factory's lease beat and checkpoint to the cloud lease. */
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

const DEADLINE = 8000
/** The most questions of one account in a minute. A busy computer has up to 48 for each factory, and a first
 * upload some hundred, so this is only for what goes wrong. */
const MOST = 6000

async function ask(factoryId, asked) {
  const base = process.env.SPOOL_LEASE_URL
  const token = process.env.SPOOL_LEASE_TOKEN
  if (!base || !token) return json({error: 'unavailable'}, 503)
  // Below the ten seconds of this route, so that it can still say what went wrong.
  const signal = AbortSignal.timeout(DEADLINE)
  const send = () => fetch(base.replace(/\/$/, '') + '/lease/' + encodeURIComponent(factoryId), {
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
    if (signal.aborted || asked.op !== 'status' || !(error instanceof TypeError)) return lost()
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
}

export const POST = route('POST', async ({user, store, body}) => {
  const minute = Math.floor(Date.now() / 60000) * 60000
  if (await store.hitLimit(`cloud-writer:${user.user_id}`, minute) > MOST) return json({error: 'slow_down'}, 429)
  const factory = await ownedFactory(store, user.user_id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  const {factory_id, ...asked} = body
  return ask(factory.factory_id, asked)
})

/** The lease deletes all that it keeps of one factory. The status of its answer says whether it did. */
export async function forget(factoryId) {
  // A site without a lease never gave it anything.
  if (!process.env.SPOOL_LEASE_URL) return 200
  return (await ask(factoryId, {op: 'forget'})).status
}
