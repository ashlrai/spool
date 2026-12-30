/** Grant store for Connect. Tokens stay here and never leave in a reply. */
import { createHash, randomBytes } from 'node:crypto'

const grants = new Map()
const sessions = new Map()

export function resetStore() {
  grants.clear()
  sessions.clear()
}

export function putSession(id, user) {
  sessions.set(hash(id), user)
}

export function sessionOf(request) {
  const cookie = request.headers.get('cookie') ?? ''
  const match = /(?:^|;\s*)spool_session=([^;]+)/.exec(cookie)
  if (!match) return null
  return sessions.get(hash(match[1])) ?? null
}

export function grantsOf(userId) {
  return [...grants.values()].filter(row => row.user === userId)
}

const hash = value => createHash('sha256').update(value).digest('hex')
const json = (body, status) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  },
})

export function handler() {
  return async function POST(request) {
    if (request.method !== 'POST') return json({ error: 'Method not allowed' }, 405)
    const user = sessionOf(request)
    if (!user) return json({ error: 'signed_out' }, 401)
    let body
    try {
      body = await request.json()
    } catch {
      return json({ error: 'Invalid connect' }, 400)
    }
    const provider = typeof body?.provider === 'string' ? body.provider.trim() : ''
    if (!/^[a-z][a-z0-9_-]{0,31}$/.test(provider)) return json({ error: 'Invalid connect' }, 400)
    if (body.oauth === true) {
      return json({ provider, authorize: `https://spoolsf.com/connect?provider=${provider}` }, 200)
    }
    const token = typeof body?.token === 'string' ? body.token : ''
    if (!token) return json({ error: 'Invalid connect' }, 400)
    const id = `gnt_${randomBytes(8).toString('hex')}`
    grants.set(id, {
      id,
      user: user.id,
      provider,
      token,
      kind: body.kind === 'computer' ? 'computer' : 'plan',
      name: typeof body.name === 'string' && body.name.trim() ? body.name.trim() : provider,
    })
    return json({ id, provider, stored: true }, 200)
  }
}

export const POST = handler()
