import {planById} from '../../lib/pricing.mjs'
// The billing view of a plan omits hosted_factory.
import pricing from '../../pricing.json' with {type: 'json'}
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

function withinGrace(untilAt) {
  const until = Number(untilAt)
  const grace = Number(process.env.SPOOL_PAST_DUE_GRACE_SECONDS ?? 259200)
  if (!Number.isSafeInteger(grace) || grace < 0) return false
  return until > 0 && until > Math.floor(Date.now() / 1000) - grace
}

export const POST = route('POST', async ({user: {user_id}, store, body: {factory_id, epoch}}) => {
  if (!factory_id || !Number.isInteger(epoch)) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)

  const {plan, status, until_at} = await store.entitlement(user_id) ?? {}
  if (planById(pricing, plan)?.hosted_factory !== true || !['active', 'trialing', 'past_due'].includes(status)) {
    return json({error: 'factory_not_entitled'}, 403)
  }
  if (status === 'past_due' && !withinGrace(until_at)) return json({error: 'past_due'}, 403)

  if (!await store.takeLease({user_id, factory_id, holder: user_id, epoch})) return json({error: 'stale_epoch'}, 409)
  return json({holder: user_id, epoch})
})
