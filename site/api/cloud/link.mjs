// The billing view of a plan omits what it does not name.
import pricing from '../../pricing.json' with {type: 'json'}
import {planById} from '../../lib/pricing.mjs'
import {json, route} from './device.mjs'
import {forget} from './writer.mjs'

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

export const GET = route('GET', async ({user, store}) => {
  const [rows, limit] = await Promise.all([store.factories(user.user_id), factoryLimit(store, user.user_id)])
  const factories = rows
    .map(({factory_id, pool_sha256}) => ({factory_id, pool_sha256}))
    .sort((a, b) => a.factory_id < b.factory_id ? -1 : a.factory_id > b.factory_id ? 1 : 0)
  return json({
    factories,
    linked_factories: factories.length,
    factory_limit: limit,
    remaining_factories: limit === null ? null : Math.max(0, limit - factories.length),
  })
})

export const POST = route('POST', async ({user, store, body}) => {
  if (!body.factory_id || !body.pool_sha256) return json({error: 'missing'}, 400)
  if (typeof body.factory_id !== 'string' || !plain.test(body.factory_id)) return json({error: 'factory_id'}, 400)
  if (body.vault) return json({error: 'vault'}, 400)
  const limit = await factoryLimit(store, user.user_id)
  const factories = await store.factories(user.user_id)
  const existing = factories.find(row => row.factory_id === body.factory_id)
  if (!existing && limit !== null && factories.length >= limit) {
    return json({error: 'factory_limit', limit}, 409)
  }
  if (existing?.pool_sha256 !== body.pool_sha256) {
    const mine = await store.addFactory({user_id: user.user_id, factory_id: body.factory_id, pool_sha256: body.pool_sha256})
    if (!mine) return json({error: 'taken'}, 409)
  }
  // A factory begins empty. A lease that is older than this answers 400, because it cannot do that yet.
  if (!existing && ![200, 400].includes(await forget(body.factory_id))) {
    await store.dropFactory(user.user_id, body.factory_id)
    return json({error: 'still_kept'}, 503)
  }
  const result = {linked: true, factory_id: body.factory_id}
  if (body.capacity === true) {
    result.linked_factories = factories.length + (existing ? 0 : 1)
    result.remaining_factories = limit === null ? null : Math.max(0, limit - result.linked_factories)
  }
  return json(result)
})
