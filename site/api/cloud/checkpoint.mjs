import {sha256} from '../../lib/cloud.mjs'
import {json, route} from './device.mjs'
import {ownedFactory} from './state.mjs'

/** Never a vault, a pairing, a key, a setting or a chat. */
const allowed = new Set(['factory_id', 'jobs', 'receipts', 'runs', 'plans'])

/** What a view may ask for in `parts`. factory_id always rides along. */
const selectable = new Set(['jobs', 'receipts', 'runs', 'plans'])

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

/** A content version is the hash of the filtered checkpoint as it is sent. */
const versionOf = checkpoint => sha256(JSON.stringify(checkpoint))
const tagOf = version => `"${version}"`

/** A json answer that also names its version. */
function tagged(body, version, status = 200) {
  const response = json(body, status)
  response.headers.set('etag', tagOf(version))
  return response
}

/** Whether If-None-Match holds the tag: alone, in a list, weak or as a star. */
function hasTag(header, tag) {
  return (header ?? '').split(',').some(part => {
    const value = part.trim().replace(/^W\//, '')
    return value === '*' || value === tag
  })
}

/** factory_id and the asked-for parts, in the order the checkpoint keeps them. */
function pick(checkpoint, parts) {
  const wanted = new Set(parts.split(','))
  const chosen = {}
  for (const [key, value] of Object.entries(checkpoint)) {
    if (key === 'factory_id' || wanted.has(key)) chosen[key] = value
  }
  return chosen
}

async function get(request, {user: {user_id}, store, query}) {
  const factory_id = query.get('factory_id')
  if (!factory_id) return json({error: 'missing'}, 400)
  const parts = query.get('parts')
  if (parts !== null && (query.get('since') !== null ||
      parts.split(',').some(name => !selectable.has(name)))) {
    return json({error: 'parts'}, 400)
  }
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  const row = await store.checkpointOf(user_id, factory_id)
  if (!row) return json({error: 'missing'}, 404)
  const result = filtered(JSON.parse(row.body))
  if (result.error) return json(result, 400)
  const selected = parts === null ? result.checkpoint : pick(result.checkpoint, parts)
  const version = versionOf(selected)
  if (hasTag(request.headers.get('if-none-match'), tagOf(version))) {
    return new Response(null, {
      status: 304, headers: {'cache-control': 'no-store', etag: tagOf(version)},
    })
  }
  const since = query.get('since')
  if (since !== null) {
    if (!/^[0-9a-f]{64}$/.test(since)) return json({error: 'since'}, 400)
    const body = since === version
      ? {kind: 'unchanged', version}
      : {kind: 'snapshot', version, checkpoint: result.checkpoint}
    return tagged(body, version)
  }
  return tagged(selected, version)
}

/** For the standby that takes over, or the computer that comes back. */
export const GET = request => route('GET', context => get(request, context))(request)

export const POST = route('POST', async ({user: {user_id}, store, body, query}) => {
  const merge = query.get('merge')
  const base = query.get('base')
  if ((merge !== null && merge !== '1') || (merge === '1' && base === null)) {
    return json({error: 'merge'}, 400)
  }
  const result = filtered(body)
  if (result.error) return json(result, 400)
  const {factory_id} = body
  if (!factory_id) return json({error: 'missing'}, 400)
  if (!await ownedFactory(store, user_id, factory_id)) return json({error: 'unlinked'}, 400)
  if (base !== null && !/^[0-9a-f]{64}$/.test(base)) return json({error: 'base'}, 400)
  const row = await store.checkpointOf(user_id, factory_id)
  // A named base guards the write: only what it saw may be replaced.
  const changed = now => json({error: 'checkpoint_changed', version: now ? sha256(now.body) : null}, 409)
  if (base !== null && (!row || sha256(row.body) !== base)) return changed(row)
  let checkpoint = result.checkpoint
  const dropped = new Set(result.dropped)
  // A merge keeps every stored part the request leaves out.
  if (merge === '1') {
    let parsed = null
    try {
      parsed = JSON.parse(row.body)
    } catch {}
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return json({error: 'unavailable'}, 503)
    }
    const kept = filtered(parsed)
    if (kept.error) return json(kept, 400)
    for (const where of kept.dropped) dropped.add(where)
    checkpoint = {...kept.checkpoint, ...result.checkpoint}
  }
  const stored = JSON.stringify(checkpoint)
  const version = sha256(stored)
  const response = {stored: true, factory_id}
  if (dropped.size) response.dropped = [...dropped]
  if (query.get('versioned') === '1') response.version = version
  if (row?.body === stored) response.unchanged = true
  else if (!await store.saveCheckpoint({user_id, factory_id, body: stored}, base)) {
    // Another one saved since this one looked.
    return changed(await store.checkpointOf(user_id, factory_id))
  }
  return tagged(response, version)
})
