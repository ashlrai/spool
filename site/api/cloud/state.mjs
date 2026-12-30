/** Factory links, leases, heartbeats, checkpoints and grants. Postgres when DATABASE_URL is set. */
import {postgres} from '../../lib/postgres.mjs'
import {memoryStore, openStore} from '../../lib/store.mjs'

function memoryState() {
  const factories = new Map()
  const leases = new Map()
  const beats = new Map()
  const checkpoints = new Map()
  const grants = new Map()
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
    async saveGrant(row) {
      grants.set(row.user_id + ':' + row.grant_id, row)
    },
    async grants(userId) {
      return [...grants.values()].filter(row => row.user_id === userId)
    },
  }
}

function neonUrl(databaseUrl) {
  const host = new URL(databaseUrl.replace(/^postgres(ql)?:/, 'https:')).hostname
  const api = host.startsWith('api.') ? host : host.replace(/^[^.]+/, 'api.')
  return `https://${api}/sql`
}

function grantQuery(url) {
  if (new URL(url.replace(/^postgres(ql)?:/, 'https:')).hostname.endsWith('.neon.tech')) {
    const endpoint = neonUrl(url)
    return async (text, params = []) => {
      const response = await fetch(endpoint, {
        method: 'POST',
        headers: {'Content-Type': 'application/json', 'Neon-Connection-String': url},
        body: JSON.stringify({query: text, params}),
      })
      if (!response.ok) throw new Error('store')
      const body = await response.json()
      return body.rows ?? []
    }
  }
  return postgres(url, {ca: process.env.DATABASE_CA})
}

function sqlGrants(url) {
  const query = grantQuery(url)
  return {
    kind: 'sql',
    async ready() {
      const opened = openStore()
      if (opened) await opened.ready()
    },
    async saveGrant(row) {
      await query(
        'INSERT INTO grants (user_id, grant_id, ciphertext, scope) VALUES ($1, $2, $3, $4)',
        [row.user_id, row.grant_id, row.ciphertext, row.scope],
      )
    },
    async grants(userId) {
      return query('SELECT user_id, grant_id, ciphertext, scope FROM grants WHERE user_id = $1', [userId])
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

let accounts = memoryStore()

export function accountStore() {
  const url = process.env.DATABASE_URL
  if (typeof url === 'string' && /^postgres(ql)?:\/\//.test(url)) return openStore()
  return accounts
}

export function resetAccounts() {
  accounts = memoryStore()
}

export async function grantStore() {
  if (injected?.saveGrant) {
    await injected.ready()
    return injected
  }
  const url = process.env.DATABASE_URL
  if (typeof url === 'string' && /^postgres(ql)?:\/\//.test(url)) {
    const opened = sqlGrants(url)
    await opened.ready()
    return opened
  }
  return standIn()
}
