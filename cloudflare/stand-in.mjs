/**
 * The lease as it is deployed, for the tests: on this computer, with a stand-in for the one class that
 * only Cloudflare has. As a program it listens, prints where, and lives as long as its input is open.
 * SPOOL_TEST_TURNS says how many times as quick its clock is.
 */
import {register} from 'node:module'

const base = 'data:text/javascript,export class DurableObject { constructor(ctx, env) { this.ctx = ctx; this.env = env } }'
register('data:text/javascript,' + encodeURIComponent(`
  export const resolve = (name, context, next) =>
    name === 'cloudflare:workers' ? {url: ${JSON.stringify(base)}, shortCircuit: true} : next(name, context)
`))
const {default: worker, Lease} = await import('./worker.mjs')

/** Storage as the platform has it: a copy goes in and a copy comes out, and there are limits. */
function memory() {
  const kept = new Map()
  const few = keys => {
    if (keys.length > 128) throw new RangeError('Maximum number of keys is 128.')
    return keys
  }
  const set = (key, value) => {
    if (JSON.stringify(value).length > 2_000_000) throw new RangeError('Values cannot be larger than 2 MB.')
    kept.set(key, structuredClone(value))
  }
  return {
    get: async keys => Array.isArray(keys)
      ? new Map(few(keys).filter(key => kept.has(key)).map(key => [key, structuredClone(kept.get(key))]))
      : structuredClone(kept.get(keys)),
    put: async (key, value) => typeof key === 'string' ? set(key, value) : few(Object.keys(key)).forEach(name => set(name, key[name])),
    delete: async keys => [keys].flat().length && few([keys].flat()).forEach(key => kept.delete(key)),
    deleteAll: async () => kept.clear(),
    kept,
  }
}

export function standIn(token) {
  const factories = new Map()
  const storages = new Map()
  const LEASE = {
    idFromName: name => name,
    get(name) {
      if (!factories.has(name)) {
        storages.set(name, memory())
        factories.set(name, new Lease({storage: storages.get(name)}, {}))
      }
      return factories.get(name)
    },
  }
  return {
    storages,
    fetch: request => worker.fetch(request, {SPOOL_LEASE_TOKEN: token, LEASE}),
  }
}

if (process.argv[1] === import.meta.filename) {
  const {createServer} = await import('node:http')
  const {fetch} = standIn(process.env.SPOOL_LEASE_TOKEN)
  const {now} = Date
  const began = now()
  Date.now = () => began + (now() - began) * Number(process.env.SPOOL_TEST_TURNS ?? 1)
  const server = createServer(async (request, response) => {
    const parts = []
    for await (const part of request) parts.push(part)
    const answer = await fetch(new Request('http://127.0.0.1' + request.url, {
      method: request.method, headers: request.headers, body: parts.length ? Buffer.concat(parts) : undefined,
    }))
    const text = await answer.text()
    response.writeHead(answer.status, {'content-type': 'application/json', 'content-length': Buffer.byteLength(text)})
    response.end(text)
  })
  server.listen(0, '127.0.0.1', () => console.log(server.address().port))
  process.stdin.on('end', () => process.exit()).resume()
}
