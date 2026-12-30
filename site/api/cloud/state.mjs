/** Factory links, leases, heartbeats and checkpoints. Postgres when DATABASE_URL is set. */
import {openStore} from '../../lib/store.mjs'

function memoryState() {
  const factories = new Map()
  const leases = new Map()
  const beats = new Map()
  const checkpoints = new Map()
  const key = (userId, factoryId) => userId + ':' + factoryId
  return {
    kind: 'memory',
    async ready() {},
    async factories(userId) {
      return [...factories.values()].filter(row => row.user_id === userId)
    },
    async addFactory(row) {
      factories.set(key(row.user_id, row.factory_id), row)
    },
    async lease(userId, factoryId) {
      return leases.get(key(userId, factoryId)) ?? null
    },
    async takeLease(row) {
      const id = key(row.user_id, row.factory_id)
      if (leases.has(id) && row.epoch <= leases.get(id).epoch) return false
      leases.set(id, row)
      return true
    },
    async beat(userId, factoryId) {
      beats.set(key(userId, factoryId), Date.now())
    },
    async beatOf(userId, factoryId) {
      return beats.get(key(userId, factoryId)) ?? null
    },
    async saveCheckpoint(row) {
      checkpoints.set(key(row.user_id, row.factory_id), row)
    },
    async checkpointOf(userId, factoryId) {
      return checkpoints.get(key(userId, factoryId)) ?? null
    },
  }
}

let shared = memoryState()
let injected = null

export function useStore(store) {
  injected = store ?? null
}

export function standIn() {
  return injected ?? shared
}

export function resetState() {
  shared = memoryState()
  injected = null
}

export async function cloudStore() {
  if (injected) {
    await injected.ready()
    return injected
  }
  const url = process.env.DATABASE_URL
  if (typeof url === 'string' && /^postgres(ql)?:\/\//.test(url)) {
    const opened = openStore()
    if (!opened) return shared
    await opened.ready()
    return opened
  }
  return shared
}

export async function ownedFactory(store, userId, factoryId) {
  const rows = await store.factories(userId)
  if (!factoryId) return rows[0] ?? null
  return rows.find(row => row.factory_id === factoryId) ?? null
}
