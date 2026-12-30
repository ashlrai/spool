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
const keysOf = (name, pieces) => Array.from({length: pieces}, (_, at) => `${name}:${at}`)
const piecesOf = text => Math.max(1, Math.ceil(text.length / PIECE))

async function sha256(text) {
  const sum = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))
  return [...new Uint8Array(sum)].map(byte => byte.toString(16).padStart(2, '0')).join('')
}

function* groups(list, size) {
  for (let at = 0; at < list.length; at += size) yield list.slice(at, at + size)
}

async function write(storage, texts) {
  const entries = texts.flatMap(([name, text]) =>
    keysOf(name, piecesOf(text)).map((key, at) => [key, text.slice(at * PIECE, (at + 1) * PIECE)]))
  await Promise.all([...groups(entries, KEYS)].map(some => storage.put(Object.fromEntries(some))))
}

async function read(storage, name, pieces) {
  let text = ''
  for (const some of groups(keysOf(name, pieces), KEYS)) {
    const found = await storage.get(some)
    text += some.map(key => found.get(key)).join('')
  }
  return text
}

/** A list with a line for each job gets longer than a value may be, so it is a text too. The next one
 * is written beside it, and counts once all of it is there. */
async function keep(storage, name, list) {
  const side = (await storage.get(name))?.side === 'a' ? 'b' : 'a'
  const text = JSON.stringify(list)
  await write(storage, [[`${name}:${side}`, text]])
  await storage.put(name, {side, pieces: piecesOf(text)})
}

/** Such a list, or null. An older lease kept it as it is. */
async function kept(storage, name) {
  const found = await storage.get(name) ?? null
  return found?.side ? JSON.parse(await read(storage, `${name}:${found.side}`, found.pieces)) : found
}

/** Keeps texts for the next checkpoint. Nobody reads them before that is saved. */
export async function put(storage, {parts}) {
  const texts = Object.entries(parts ?? {})
  for (const [hash, text] of texts) {
    if (typeof text !== 'string' || await sha256(text) !== hash) return refuse(400, 'this part is not what its hash says')
  }
  const there = await kept(storage, 'parts') ?? {}
  await write(storage, texts.map(([hash, text]) => [`part:${hash}`, text]))
  for (const [hash, text] of texts) there[hash] = piecesOf(text)
  await keep(storage, 'parts', there)
  return {status: 200, body: {kept: texts.length}}
}

/** Takes a checkpoint once all of its parts are here. Until then it names the missing ones, and the last one stays. */
export async function save(storage, {host, epoch, computer, records}) {
  const names = Object.keys(records ?? {})
  const key = names.find(name => !known.test(name))
  if (key) return refuse(400, 'refused', {key})
  if (!names.includes('head')) return refuse(400, 'a checkpoint has a head')
  const there = await kept(storage, 'parts') ?? {}
  const wanted = new Set(Object.values(records))
  const missing = [...wanted].filter(hash => !Object.hasOwn(there, hash))
  if (missing.length) return {status: 200, body: {stored: false, missing}}
  await keep(storage, 'checkpoint', {host, epoch, computer, records})
  // Until here the last checkpoint counted, with all of its texts.
  const old = Object.entries(there).filter(([hash]) => !wanted.has(hash))
  const keys = old.flatMap(([hash, pieces]) => keysOf(`part:${hash}`, pieces))
  for (const [hash] of old) delete there[hash]
  if (old.length) await keep(storage, 'parts', there)
  await Promise.all([...groups(keys, KEYS)].map(some => storage.delete(some)))
  return {status: 200, body: {stored: true}}
}

export async function load(storage) {
  return {status: 200, body: {checkpoint: await kept(storage, 'checkpoint')}}
}

/** As many of these texts as fit into one answer, and at least one. */
export async function get(storage, {hashes}) {
  const there = await kept(storage, 'parts') ?? {}
  const parts = {}
  let much = 0
  for (const hash of hashes ?? []) {
    if (much > MUCH) break
    if (!Object.hasOwn(there, hash)) return refuse(404, 'this part is not here any more')
    parts[hash] = await read(storage, `part:${hash}`, there[hash])
    much += parts[hash].length
  }
  return {status: 200, body: {parts}}
}
