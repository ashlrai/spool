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

const before = (a, b) => a < b ? -1 : a > b ? 1 : 0

function state(now, seen) {
  if (typeof seen !== 'number' || !Number.isFinite(seen)) return 'unknown'
  return now - seen <= 60 ? 'answered' : 'silent'
}

function row(grant, now) {
  const scope = String(grant.scope ?? '')
  const [kind, provider] = scope.includes('.') ? scope.split('.', 2) : ['plan', grant.provider ?? scope]
  const current = state(now, grant.last_seen)
  return {
    id: grant.grant_id ?? grant.id,
    name: grant.name ?? provider,
    kind: grant.kind ?? kind,
    provider: grant.provider ?? provider,
    state: current,
    answered: current === 'answered',
    remaining: grant.remaining ?? ((grant.kind ?? kind) === 'plan' ? 'unknown' : null),
    reset_at: grant.reset_at ?? grant.resets_at ?? null,
    job: grant.job ?? null,
  }
}

async function factory(store, userId, row) {
  const [lease, checkpoint] = await Promise.all([
    store.lease(userId, row.factory_id),
    store.checkpointOf(userId, row.factory_id),
  ])
  return {factory_id: row.factory_id, lease_epoch: lease ? Number(lease.epoch) : null, has_checkpoint: checkpoint != null}
}

export function handler() {
  return request => answered(async () => {
    if (request.method !== 'GET') return json({error: 'Method not allowed'}, 405)
    const {store, user} = await signedIn(request)
    if (!user) return json({error: 'signed_out'}, 401)
    const [grants, factories] = await Promise.all([store.grants(user.user_id), store.factories(user.user_id)])
    const now = Date.now() / 1000
    const resources = grants.map(grant => row(grant, now))
      .sort((a, b) => before(a.kind, b.kind) || before(a.name, b.name) || before(String(a.id), String(b.id)))
    const linked = await Promise.all(factories.map(row => factory(store, user.user_id, row)))
    return json({resources, factories: linked}, 200)
  })
}

export const GET = handler()
