/** Allowlisted checkpoint kept beside the lease. Vault and pairing stay out. */
const allowed = new Set(['factory_id', 'jobs', 'queue', 'receipts', 'runs', 'plans', 'version', 'made_at', 'common', 'paused', 'active', 'registered', 'campaigns', 'capacity'])
const refused = new Set(['vault', 'pairing', 'auth', 'config', 'push', 'chat'])

export function accept(body) {
  if (!body || typeof body !== 'object' || Array.isArray(body)) {
    return {ok: false, status: 400, error: 'body'}
  }
  for (const key of Object.keys(body)) {
    if (refused.has(key) || !allowed.has(key)) return {ok: false, status: 400, error: 'refused', key}
  }
  const text = JSON.stringify(body)
  if (text.length > 200_000) return {ok: false, status: 413, error: 'checkpoint is too large'}
  return {ok: true, body}
}
