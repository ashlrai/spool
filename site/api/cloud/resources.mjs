import {signedIn} from './connect.mjs'
import {answered} from './device.mjs'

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
  return request => answered(async () => {
    if (request.method !== 'GET') return json({error: 'Method not allowed'}, 405)
    const {store, user} = await signedIn(request)
    if (!user) return json({error: 'signed_out'}, 401)
    return json({resources: (await store.grants(user.user_id)).map(row)}, 200)
  })
}

export const GET = handler()
