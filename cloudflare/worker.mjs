/** Routes one factory to its lease. The token stays in the Worker secret. */
import {Lease} from './lease-do.mjs'

export {Lease}

export default {
  async fetch(request, env) {
    if (!env.SPOOL_LEASE_TOKEN) return Response.json({error: 'missing SPOOL_LEASE_TOKEN'}, {status: 503})
    const header = request.headers.get('authorization') ?? ''
    if (header !== 'Bearer ' + env.SPOOL_LEASE_TOKEN) return Response.json({error: 'signed_out'}, {status: 401})
    if (request.method !== 'POST') return Response.json({error: 'method'}, {status: 405})
    const parts = new URL(request.url).pathname.split('/').filter(Boolean)
    if (parts[0] !== 'lease' || !parts[1] || parts.length !== 2) return Response.json({error: 'not_found'}, {status: 404})
    const stub = env.LEASE.get(env.LEASE.idFromName(parts[1]))
    return stub.fetch(request)
  },
  async scheduled(_event, env) {
    // Each factory alarm already runs the brain. The cron keeps the Worker awake
    // and refuses to run when the lease secret is missing.
    if (!env.SPOOL_LEASE_TOKEN) throw new Error('missing SPOOL_LEASE_TOKEN')
  },
}
