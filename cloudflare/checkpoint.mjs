/**
 * What the other computer needs to go on, kept beside the lease in records: one for each job, run and
 * plan, and `head` for the rest. A record goes by the hash of its text, so only what changed is sent.
 * No other name is taken, so a vault, a pairing, a key, a setting or a chat stays out.
 */
const known = /^(head|(jobs|runs|plans|registered)\/[\w.-]{1,200})$/
/** A value may have 2 MB, and a character can need two bytes. */
const PIECE = 500_000
/** One call to the storage takes 128 keys. */
const KEYS = 128
/** About how much one answer holds. The site passes on 4.5 MB, and a text can get longer on its way. */
const MUCH = 2_000_000

const refuse = (status, error, more) => ({status, body: {error, ...more}})
const keysOf = ([hash, pieces]) => Array.from({length: pieces}, (_, at) => `part:${hash}:${at}`)

async function sha256(text) {
  const sum = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))
  return [...new Uint8Array(sum)].map(byte => byte.toString(16).padStart(2, '0')).join('')
}

function* groups(list, size) {
  for (let at = 0; at < list.length; at += size) yield list.slice(at, at + size)
}

/** Keeps texts for the next checkpoint. Nobody reads them before that is saved. */
export async function put(storage, {parts}) {
  const texts = Object.entries(parts ?? {})
  for (const [hash, text] of texts) {
    if (typeof text !== 'string' || await sha256(text) !== hash) return refuse(400, 'this part is not what its hash says')
  }
  const kept = await storage.get('parts') ?? {}
  // From here on nothing waits, so all of it is written or nothing.
  const entries = texts.flatMap(([hash, text]) => {
    kept[hash] = Math.max(1, Math.ceil(text.length / PIECE))
    return keysOf([hash, kept[hash]]).map((key, at) => [key, text.slice(at * PIECE, (at + 1) * PIECE)])
  })
  for (const some of groups(entries, KEYS)) storage.put(Object.fromEntries(some))
  storage.put('parts', kept)
  return {status: 200, body: {kept: texts.length}}
}

/** Takes a checkpoint once all of its parts are here. Until then it names the missing ones, and the last one stays. */
export async function save(storage, {host, epoch, records}) {
  const names = Object.keys(records ?? {})
  const key = names.find(name => !known.test(name))
  if (key) return refuse(400, 'refused', {key})
  if (!names.includes('head')) return refuse(400, 'a checkpoint has a head')
  const kept = await storage.get('parts') ?? {}
  const wanted = new Set(Object.values(records))
  const missing = [...wanted].filter(hash => !Object.hasOwn(kept, hash))
  if (missing.length) return {status: 200, body: {stored: false, missing}}
  const old = Object.entries(kept).filter(([hash]) => !wanted.has(hash))
  for (const some of groups(old.flatMap(keysOf), KEYS)) storage.delete(some)
  storage.put({
    parts: Object.fromEntries(Object.entries(kept).filter(([hash]) => wanted.has(hash))),
    checkpoint: {host, epoch, records},
  })
  return {status: 200, body: {stored: true}}
}

export async function load(storage) {
  return {status: 200, body: {checkpoint: await storage.get('checkpoint') ?? null}}
}

/** As many of these texts as fit into one answer, and at least one. */
export async function get(storage, {hashes}) {
  const kept = await storage.get('parts') ?? {}
  const parts = {}
  let much = 0
  for (const hash of hashes ?? []) {
    if (much > MUCH) break
    if (!Object.hasOwn(kept, hash)) return refuse(404, 'this part is not here any more')
    parts[hash] = ''
    for (const some of groups(keysOf([hash, kept[hash]]), KEYS)) {
      const pieces = await storage.get(some)
      parts[hash] += some.map(key => pieces.get(key)).join('')
    }
    much += parts[hash].length
  }
  return {status: 200, body: {parts}}
}
