// The billing view of a plan omits what it does not name.
import pricing from '../../pricing.json' with {type: 'json'}
import {planById} from '../../lib/pricing.mjs'
import {json, route} from './device.mjs'

/** An ID is a part of an address, where its lease is, so it is one plain word. */
const plain = /^[A-Za-z0-9_-]{1,128}$/

const live = ['active', 'trialing', 'past_due']

/** The most factories that this account may link, or null. Only a plan with `factory_limit` has one. */
async function factoryLimit(store, userId) {
  if (!pricing.plans.some(plan => 'factory_limit' in plan)) return null
  const row = await store.entitlement(userId)
  const plan = planById(pricing, live.includes(row?.status) ? row.plan : 'local')
  return Number.isSafeInteger(plan?.factory_limit) && plan.factory_limit >= 0 ? plan.factory_limit : null
}

export const POST = route('POST', async ({user, store, body}) => {
  if (!body.factory_id || !body.pool_sha256) return json({error: 'missing'}, 400)
  if (typeof body.factory_id !== 'string' || !plain.test(body.factory_id)) return json({error: 'factory_id'}, 400)
  if (body.vault) return json({error: 'vault'}, 400)
  const limit = await factoryLimit(store, user.user_id)
  if (limit !== null) {
    const linked = await store.factories(user.user_id)
    // To link a factory once more adds none, so it is always allowed.
    if (linked.length >= limit && !linked.some(row => row.factory_id === String(body.factory_id))) {
      return json({error: 'factory_limit', limit}, 409)
    }
  }
  const mine = await store.addFactory({user_id: user.user_id, factory_id: body.factory_id, pool_sha256: body.pool_sha256})
  if (!mine) return json({error: 'taken'}, 409)
  return json({linked: true, factory_id: body.factory_id})
})
