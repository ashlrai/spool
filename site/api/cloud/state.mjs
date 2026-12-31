/** Where the cloud routes keep what they know: the account store of the site. A test gives them one of its own. */
import {openStore} from '../../lib/store.mjs'

let given = null

export function useStore(store) {
  given = store
  return store
}

export async function cloudStore() {
  const store = given ?? openStore()
  if (!store) throw Object.assign(new Error('store'), {code: 'DATABASE_URL is not set'})
  await store.ready()
  return store
}

export async function ownedFactory(store, userId, factoryId) {
  const rows = await store.factories(userId)
  if (!factoryId) return rows[0] ?? null
  return rows.find(row => row.factory_id === factoryId) ?? null
}

/** What the lease knows of a factory. The program speaks only to that, so the store hears nothing of a computer
 * that works. Null before one has, and without an answer soon, because the rest of a page does not wait for it. */
export async function leaseOf(factoryId) {
  const {SPOOL_LEASE_URL: base, SPOOL_LEASE_TOKEN: token} = process.env
  if (!base || !token) return null
  try {
    const reply = await fetch(base.replace(/\/$/, '') + '/lease/' + encodeURIComponent(factoryId), {
      method: 'POST',
      headers: {authorization: 'Bearer ' + token, 'content-type': 'application/json', 'user-agent': 'spool-cloud-lease'},
      body: JSON.stringify({op: 'status'}),
      signal: AbortSignal.timeout(2000),
    })
    const {holder, epoch, last_beat} = await reply.json()
    return reply.ok && last_beat > 0 ? {holder, epoch, last_beat} : null
  } catch {
    return null
  }
}
