import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

export const GET = route('GET', async ({user: {user_id, login, name}, store}) => {
  const factory = await ownedFactory(store, user_id)
  const lease = factory && await store.lease(user_id, factory.factory_id)
  const entitlement = await store.entitlement(user_id)
  return json({
    user: {id: user_id, login, name},
    entitlement: {
      plan: entitlement?.plan ?? '', status: entitlement?.status ?? 'none',
      until: Number(entitlement?.until_at ?? 0), interval: entitlement?.interval ?? '',
    },
    link: factory ? {factory_id: factory.factory_id} : null,
    lease: lease ? {holder: lease.holder, epoch: Number(lease.epoch)} : null,
  })
})
