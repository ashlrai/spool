import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

const revertWindow = 7 * 86_400
const seconds = value => Number.isSafeInteger(value) && value >= 0

function outcomes(receipts) {
  const counts = {verified: 0, waiting: 0, reverted: 0, ignored: 0, charged: false}
  if (!Array.isArray(receipts)) return counts

  const now = Math.floor(Date.now() / 1000)
  const seen = new Set()
  for (const receipt of receipts) {
    const {type, id, merged_at, checks_passed, reverted_at = null} = receipt ?? {}
    const validId = Number.isSafeInteger(id) || (typeof id === 'string' && id.trim())
    if (type !== 'pull_request' || !validId || typeof checks_passed !== 'boolean' ||
        (merged_at !== null && !seconds(merged_at)) ||
        (reverted_at !== null && (!seconds(reverted_at) || merged_at === null || reverted_at < merged_at))) {
      counts.ignored++
      continue
    }
    if (!checks_passed || merged_at === null || merged_at > now || seen.has(id)) continue
    seen.add(id)

    const deadline = merged_at + revertWindow
    if (reverted_at !== null && reverted_at <= now && reverted_at <= deadline) counts.reverted++
    else if (now <= deadline) counts.waiting++
    else counts.verified++
  }
  return counts
}

export const GET = route('GET', async ({user: {user_id, login, name}, store, query}) => {
  const factory_id = query.get('factory_id')
  const factory = await ownedFactory(store, user_id, factory_id)
  if (factory_id !== null && factory?.factory_id !== factory_id) return json({error: 'unlinked'}, 400)
  const lease = factory && await store.lease(user_id, factory.factory_id)
  const checkpoint = factory && await store.checkpointOf(user_id, factory.factory_id)
  const entitlement = await store.entitlement(user_id)
  return json({
    user: {id: user_id, login, name},
    entitlement: {
      plan: entitlement?.plan ?? '', status: entitlement?.status ?? 'none',
      until: Number(entitlement?.until_at ?? 0), interval: entitlement?.interval ?? '',
    },
    link: factory ? {factory_id: factory.factory_id} : null,
    lease: lease ? {holder: lease.holder, epoch: Number(lease.epoch)} : null,
    outcomes: outcomes(checkpoint && JSON.parse(checkpoint.body)?.receipts),
  })
})
