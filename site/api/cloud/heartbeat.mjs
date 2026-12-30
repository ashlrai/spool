import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

// Same grace as POST /api/cloud/lease: a known until_at strictly inside the window.
function withinGrace(untilAt) {
  const until = Number(untilAt)
  const grace = Number(process.env.SPOOL_PAST_DUE_GRACE_SECONDS ?? 259200)
  if (!Number.isSafeInteger(grace) || grace < 0) return false
  return until > 0 && until > Math.floor(Date.now() / 1000) - grace
}

export const POST = route('POST', async ({user, store, body}) => {
  const factory = await ownedFactory(store, user.user_id, body.factory_id)
  if (!factory) return json({error: 'unlinked'}, 400)
  if (body.epoch !== undefined && !(Number.isSafeInteger(body.epoch) && body.epoch >= 0)) {
    return json({error: 'invalid_epoch'}, 400)
  }
  const lease = await store.lease(user.user_id, factory.factory_id)
  if (lease && body.epoch !== undefined && body.epoch !== Number(lease.epoch)) {
    return json({error: 'stale_epoch', epoch: Number(lease.epoch)}, 409)
  }
  await store.beat(user.user_id, factory.factory_id)
  const response = {ok: true, factory_id: factory.factory_id}
  const {status, until_at} = await store.entitlement(user.user_id) ?? {}
  if (status === 'canceled' || status === 'incomplete_expired') {
    response.control = {action: 'checkpoint_and_stop', reason: 'subscription_ended'}
  } else if (status === 'past_due' && !withinGrace(until_at)) {
    response.control = {action: 'checkpoint_and_stop', reason: 'past_due'}
  }
  return json(response)
})
