import {grantsOf, sessionOf} from './connect.mjs'

const json = (body, status) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-store',
    'X-Content-Type-Options': 'nosniff',
  },
})

function row(grant) {
  const scope = String(grant.scope ?? '')
  const [kind, provider] = scope.includes('.') ? scope.split('.', 2) : ['plan', grant.provider ?? scope]
  return {
    id: grant.grant_id ?? grant.id,
    name: grant.name ?? provider,
    kind: grant.kind ?? kind,
    provider: grant.provider ?? provider,
    answered: true,
    remaining: (grant.kind ?? kind) === 'plan' ? 'unknown' : null,
    reset_at: null,
    job: null,
  }
}

export function handler() {
  return async function GET(request) {
    if (request.method !== 'GET') return json({error: 'Method not allowed'}, 405)
    const user = await sessionOf(request)
    if (!user) return json({error: 'signed_out'}, 401)
    const grants = await grantsOf(user.id)
    return json({resources: grants.map(row)}, 200)
  }
}

export const GET = handler()
