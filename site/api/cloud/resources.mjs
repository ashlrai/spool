import { grantsOf, sessionOf } from './connect.mjs'

const json = (body, status) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  },
})

function row(grant) {
  return {
    id: grant.id,
    name: grant.name,
    kind: grant.kind,
    provider: grant.provider,
    answered: true,
    remaining: grant.kind === 'plan' ? 'unknown' : null,
    reset_at: null,
    job: null,
  }
}

export function handler() {
  return async function GET(request) {
    if (request.method !== 'GET') return json({ error: 'Method not allowed' }, 405)
    const user = sessionOf(request)
    if (!user) return json({ error: 'signed_out' }, 401)
    return json({ resources: grantsOf(user.id).map(row) }, 200)
  }
}

export const GET = handler()
