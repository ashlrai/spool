import {bearer, json, memory} from './device.mjs'
import {openStore} from '../../lib/store.mjs'

export async function handler(request) {
  if (request.method !== 'GET') return json({error: 'method'}, 405)
  const who = await bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  if (process.env.VERCEL === '1' && process.env.DATABASE_URL) {
    const store = openStore()
    await store.ready()
    const factories = await store.factories(who.user.id)
    const factory = factories[0]
    const lease = factory ? await store.lease(who.user.id, factory.factory_id) : null
    const entitlement = await store.entitlement(who.user.id)
    return json({
      user: {id: who.user.id, login: who.user.login, name: who.user.name},
      entitlement: {
        plan: entitlement?.plan ?? '', status: entitlement?.status ?? 'none',
        until: entitlement?.until_at ?? 0, interval: entitlement?.interval ?? '',
      },
      link: factory ? {factory_id: factory.factory_id} : null,
      lease: lease ? {holder: lease.holder, epoch: Number(lease.epoch)} : null,
    })
  }
  const factory = [...memory().factories.values()].find(row => row.user_id === who.user.id)
  const lease = factory ? memory().leases.get(factory.factory_id) : null
  return json({
    user: {id: who.user.id, login: who.user.login, name: who.user.name},
    entitlement: {plan: '', status: 'none', until: 0, interval: ''},
    link: factory ? {factory_id: factory.factory_id} : null,
    lease: lease ? {holder: lease.holder, epoch: lease.epoch} : null,
  })
}

export const GET = handler
