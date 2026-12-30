import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

/** Never a vault, a pairing, a key, a setting or a chat. */
const allowed = new Set(['factory_id', 'jobs', 'receipts', 'runs', 'plans'])

// Match adapters/checkpoint_filter.py. Only key and keys need a word boundary.
const inside = [
  'token', 'secret', 'cookie', 'password', 'passwd', 'passphrase', 'credential',
  'apikey', 'privatekey', 'accesskey', 'sshkey', 'signingkey', 'authorization',
]

function secret(name) {
  const words = name.replace(/([a-z0-9])([A-Z])|([A-Z])([A-Z][a-z])/g, '$1$3 $2$4')
    .toLowerCase().split(/[^a-z0-9]+/)
  const joined = words.join('')
  return words.includes('key') || words.includes('keys') || inside.some(word => joined.includes(word))
}

function numbers(value) {
  if (value === null || typeof value === 'number') return true
  return typeof value === 'object' && !Array.isArray(value) &&
    Object.entries(value).every(([name, item]) =>
      (!secret(name) || name.toLowerCase().includes('token')) && numbers(item))
}

function tooDeep(value, depth = 1) {
  if (value === null || typeof value !== 'object') return false
  return depth > 100 || Object.values(value).some(item => tooDeep(item, depth + 1))
}

// Both routes own freshly parsed JSON. Deleting in place keeps __proto__ an ordinary field.
function clean(value, path, dropped) {
  if (value === null || typeof value !== 'object') return
  if (Array.isArray(value)) {
    value.forEach((item, i) => clean(item, `${path}[${i}]`, dropped))
    return
  }
  for (const [name, item] of Object.entries(value)) {
    const where = `${path}.${name}`
    if (secret(name) && !(name.toLowerCase().endsWith('tokens') && numbers(item))) {
      dropped.push(where)
      delete value[name]
    } else {
      clean(item, where, dropped)
    }
  }
}

function filtered(checkpoint) {
  const key = Object.keys(checkpoint).find(key => !allowed.has(key))
  if (key !== undefined) return {error: 'refused', key}
  // Bound every subtree before inspecting counts or discarding fields.
  if (tooDeep(checkpoint)) return {error: 'too_deep'}
  const dropped = []
  for (const [part, value] of Object.entries(checkpoint)) clean(value, part, dropped)
  return {checkpoint, dropped}
}

/** For the standby that takes over, or the computer that comes back. */
export const GET = route('GET', async ({user: {user_id}, store, query}) => {
  const factory_id = query.get('factory_id')
  if (!factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  const row = await store.checkpointOf(user_id, factory_id)
  if (!row) return json({error: 'missing'}, 404)
  const result = filtered(JSON.parse(row.body))
  return result.error ? json(result, 400) : json(result.checkpoint)
})

export const POST = route('POST', async ({user: {user_id}, store, body}) => {
  const result = filtered(body)
  if (result.error) return json(result, 400)
  const {factory_id} = body
  if (!factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  await store.saveCheckpoint({user_id, factory_id, body: JSON.stringify(result.checkpoint)})
  const response = {stored: true, factory_id}
  if (result.dropped.length) response.dropped = result.dropped
  return json(response)
})
