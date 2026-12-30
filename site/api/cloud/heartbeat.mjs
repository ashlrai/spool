import {withinGrace} from '../../lib/account.mjs'
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

export const POST = route('POST', async ({user, store, body}) => {
  const factory = await ownedFactory(store, user.user_id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  if (body.epoch !== undefined && !(Number.isSafeInteger(body.epoch) && body.epoch >= 0)) {
    return json({error: 'invalid_epoch'}, 400)
  }
  const entitlement = Promise.resolve(store.entitlement(user.user_id))
  // A stale epoch answers before this read settles, so it must not stay unhandled.
  entitlement.catch(() => {})
  const lease = await store.lease(user.user_id, factory.factory_id)
  if (lease && body.epoch !== undefined && body.epoch !== Number(lease.epoch)) {
    return json({error: 'stale_epoch', epoch: Number(lease.epoch)}, 409)
  }
  await store.beat(user.user_id, factory.factory_id)
  const response = {ok: true, factory_id: factory.factory_id}
  const {status, until_at} = await entitlement ?? {}
  if (status === 'canceled' || status === 'incomplete_expired') {
    response.control = {action: 'checkpoint_and_stop', reason: 'subscription_ended'}
  } else if (status === 'unpaid' || status === 'past_due' && !withinGrace(until_at)) {
    response.control = {action: 'checkpoint_and_stop', reason: 'past_due'}
  } else if (body.warn === true && status === 'past_due') {
    // Still inside grace: say when the factory stops.
    response.warning = {
      reason: 'past_due',
      stops_at: Number(until_at) + Number(process.env.SPOOL_PAST_DUE_GRACE_SECONDS ?? 259200),
    }
  }
  return json(response)
})
