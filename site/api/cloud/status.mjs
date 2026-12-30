import {bearer, json, memory} from './device.mjs'

export async function handler(request) {
  if (request.method !== 'GET') return json({error: 'method'}, 405)
  const who = bearer(request)
  if (!who) return json({error: 'signed_out'}, 401)
  const factory = [...memory().factories.values()].find(row => row.user_id === who.user.id)
  const lease = factory ? memory().leases.get(factory.factory_id) : null
  return json({
    user: {id: who.user.id, login: who.user.login, name: who.user.name},
    entitlement: {plan: '', status: 'none', until: 0, interval: ''},
    link: factory ? {factory_id: factory.factory_id} : null,
    lease: lease ? {holder: lease.holder, epoch: lease.epoch} : null,
  })
}
