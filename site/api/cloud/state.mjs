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
