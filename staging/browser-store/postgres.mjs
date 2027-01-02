/** Disconnected preview only. The caller supplies one restricted, already bound query function. */
import { createHash } from 'node:crypto'
import { isIP } from 'node:net'
import { exactRecord } from '../store.mjs'

const keys = ['projectId', 'origin', 'githubId', 'until']
const profile = ['user_id', 'github_id', 'login', 'name']
const session = ['user_id', 'session_hash', 'expires_at']
const digest = value => createHash('sha256').update(value).digest('hex')
const matches = (value, pattern) => typeof value === 'string' && pattern.test(value)
const stateId = value => matches(value, /^[\w-]{22}$/)
const userId = value => matches(value, /^usr_[\w-]{22}$/)
const sessionHash = value => matches(value, /^[a-f0-9]{64}$/)
const check = condition => { if (!condition) throw new Error('Browser store unavailable') }
const seconds = ms => { check(Number.isSafeInteger(ms) && ms > 0); return Math.floor(ms / 1000) }
const ok = row => { check(exactRecord(row, ['ok']) && row.ok === 1); return true }

function validScope(scope) {
  if (!exactRecord(scope, keys)) return false
  const { projectId, origin, githubId, until } = scope
  return matches(projectId, /^[a-zA-Z0-9_-]{1,128}$/)
    && matches(origin, /^https:\/\/(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/)
    && origin.length <= 261 && !/(?:\/|\.)(spoolsf\.com|ashlr\.ai|localhost|local|internal)$/.test(origin)
    && matches(githubId, /^[1-9]\d{0,15}$/) && Number.isSafeInteger(Number(githubId))
    && Number.isSafeInteger(until) && until > 0 && until <= 9999999999
}

// Bind the login, generation and scope in each statement, even after a reconnect.
// The database owner must separately verify the full privilege set and isolation.
const epoch = 'floor(extract(epoch from pg_catalog.statement_timestamp()))'
const bound = `SELECT i.invitation_id, i.github_id, i.until_at
  FROM spool_browser.invitation i JOIN pg_catalog.pg_roles r ON r.rolname = current_user
  WHERE current_user = 'spool_preview_browser' AND session_user = current_user
    AND r.rolcanlogin AND NOT (r.rolsuper OR r.rolinherit OR r.rolcreaterole OR r.rolcreatedb
      OR r.rolreplication OR r.rolbypassrls)
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members WHERE member = r.oid)
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend WHERE refclassid = 'pg_catalog.pg_authid'::regclass
      AND refobjid = r.oid AND deptype = 'o')
    AND NOT pg_catalog.has_database_privilege(pg_catalog.current_database(), 'CREATE,TEMP')
    AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace n WHERE pg_catalog.has_schema_privilege(n.oid, 'CREATE'))
    AND NOT pg_catalog.has_table_privilege('spool_browser.invitation', 'INSERT,UPDATE,DELETE,TRUNCATE,TRIGGER')
    AND NOT pg_catalog.has_any_column_privilege('spool_browser.invitation', 'INSERT,UPDATE')
    AND i.invitation_id = $1 AND i.project_id = $2 AND i.origin = $3 AND i.github_id = $4 AND i.until_at = $5`
const active = bound + ` AND i.revoked_at IS NULL AND i.until_at > ${epoch}`

const readable = `SELECT 1 AS ok FROM allowed
  WHERE pg_catalog.has_table_privilege('spool_browser.owner_profile', 'SELECT')
    AND pg_catalog.has_table_privilege('spool_browser.oauth_states', 'SELECT')
    AND pg_catalog.has_table_privilege('spool_browser.sessions', 'SELECT')
    AND pg_catalog.has_table_privilege('spool_browser.rate_limits', 'SELECT')`

// Keep each active minute intact. A racing claim on a free slot or a full table
// can refuse a request but cannot evict another current counter. No IP is stored.
const increment = `, chosen AS (
  SELECT invitation_id, coalesce(
    (SELECT slot FROM spool_browser.rate_limits WHERE invitation_id = $1 AND bucket_hash = $6),
    (SELECT min(slot) FROM spool_browser.rate_limits WHERE invitation_id = $1 AND window_start < $7),
    (SELECT coalesce(max(slot), -1) + 1 FROM spool_browser.rate_limits WHERE invitation_id = $1)
  ) AS slot FROM allowed WHERE CAST($7 AS bigint) = floor(${epoch} / 60) * 60000
)
INSERT INTO spool_browser.rate_limits (invitation_id, slot, bucket_hash, window_start, hits)
SELECT invitation_id, slot, $6, $7, 1 FROM chosen WHERE slot < 4096
ON CONFLICT (invitation_id, slot) DO UPDATE SET
  bucket_hash = excluded.bucket_hash, window_start = excluded.window_start,
  hits = CASE WHEN rate_limits.window_start < excluded.window_start THEN 1
    WHEN rate_limits.hits < 31 THEN rate_limits.hits + 1 ELSE 31 END
WHERE rate_limits.window_start < excluded.window_start
  OR (rate_limits.window_start = excluded.window_start AND rate_limits.bucket_hash = excluded.bucket_hash)
RETURNING hits`

export function previewStore(options) {
  if (!exactRecord(options, ['enabled', 'scope', 'invitationId', 'query', 'now']) || options.enabled !== true
    || typeof options.query !== 'function' || typeof options.now !== 'function' || !validScope(options.scope)
    || !matches(options.invitationId, /^[a-f0-9]{32}$/)) return null
  const { query, now, invitationId, scope } = options
  const { githubId, until } = scope
  const params = [invitationId, ...keys.map(k => scope[k])]
  const current = () => seconds(now())
  async function one(sql, values = [], cleanup = false) {
    if (!cleanup) check(current() < until)
    let rows
    try {
      rows = await query(`WITH allowed AS (${cleanup ? bound : active})\n${sql}`, [...params, ...values])
    } catch { check(false) }
    check(Array.isArray(rows) && rows.length <= 1)
    if (!rows.length) return null
    check(rows[0] && typeof rows[0] === 'object')
    return rows[0]
  }
  // Only expired rows in this invitation are eligible. Issuance rechecks the same scope.
  async function forget(table) {
    check(await one(`DELETE FROM spool_browser.${table}
      WHERE invitation_id IN (SELECT invitation_id FROM allowed) AND expires_at <= ${epoch}`) === null)
  }
  const user = row => {
    check(exactRecord(row, profile) && row.github_id === githubId && userId(row.user_id)
      && matches(row.login, /^[^\x00-\x1f\x7f]{1,128}$/) && matches(row.name, /^[^\x00]{0,512}$/))
    return { ...row }
  }
  const expiry = (value, life) => {
    const at = current()
    check(Number.isSafeInteger(value) && value > at && value <= until && value <= at + life)
    return value
  }
  const end = raw => {
    const value = matches(raw, /^[1-9]\d{0,9}$/) ? Number(raw) : raw
    check(Number.isSafeInteger(value) && value > 0 && value <= until)
    return value
  }
  return Object.freeze({
    async ready(expected) {
      if (!exactRecord(expected, keys) || !keys.every((k, i) => expected[k] === params[i + 1])) return false
      const row = await one(readable)
      return row !== null && ok(row) && current() < until
    },
    async hitLimit(bucket, windowStart) {
      check(matches(bucket, /^auth-(?:github|callback|session|signout):[0-9a-f:.]{2,45}$/)
        && isIP(bucket.slice(bucket.indexOf(':') + 1)) && windowStart === Math.floor(current() / 60) * 60000)
      const row = await one(increment, [digest(invitationId + ':' + windowStart + ':' + bucket), windowStart])
      check(exactRecord(row, ['hits']) && Number.isInteger(row.hits) && row.hits > 0 && row.hits <= 31)
      return row.hits
    },
    async saveOauth(row) {
      check(exactRecord(row, ['state', 'verifier', 'next', 'expires_at']) && stateId(row.state)
        && row.next === '/account' && matches(row.verifier, /^[\w-]{43}$/))
      const values = [digest(row.state), row.verifier, expiry(row.expires_at, 600)]
      await forget('oauth_states')
      ok(await one(`INSERT INTO spool_browser.oauth_states (invitation_id, state_hash, verifier, expires_at)
        SELECT invitation_id, $6, $7, $8 FROM allowed
        WHERE CAST($8 AS bigint) BETWEEN ${epoch} + 1 AND ${epoch} + 600 AND $8 <= until_at
        RETURNING 1 AS ok`, values))
    },
    async takeOauth(state, nowMs) {
      if (!stateId(state)) return null
      const hash = digest(state), at = seconds(nowMs)
      const row = await one(`DELETE FROM spool_browser.oauth_states
        WHERE invitation_id IN (SELECT invitation_id FROM allowed) AND state_hash = $6
          AND expires_at > $7 AND expires_at > ${epoch} AND expires_at <= $5
        RETURNING state_hash, verifier, expires_at`, [hash, at])
      if (!row) return null
      check(exactRecord(row, ['state_hash', 'verifier', 'expires_at']) && row.state_hash === hash
        && matches(row.verifier, /^[\w-]{43}$/))
      const expires_at = end(row.expires_at)
      return expires_at > Math.max(at, current()) ? { state, verifier: row.verifier, next: '/account', expires_at } : null
    },
    async userByGithub(id) {
      if (id !== githubId) return null
      const row = await one(`SELECT p.user_id, p.github_id, p.login, p.name
        FROM spool_browser.owner_profile p JOIN allowed USING (invitation_id, github_id)`)
      return row && user(row)
    },
    async userById(id) {
      if (!userId(id)) return null
      const row = await one(`SELECT p.user_id, p.github_id, p.login, p.name
        FROM spool_browser.owner_profile p JOIN allowed USING (invitation_id, github_id) WHERE p.user_id = $6`, [id])
      if (!row) return null
      const account = user(row)
      check(account.user_id === id)
      return account
    },
    async upsertUser(input) {
      const row = user(input)
      return user(await one(`INSERT INTO spool_browser.owner_profile (invitation_id, github_id, user_id, login, name)
        SELECT invitation_id, github_id, $6, $7, $8 FROM allowed WHERE true
        ON CONFLICT (invitation_id) DO UPDATE SET login = excluded.login, name = excluded.name
        WHERE owner_profile.github_id = excluded.github_id
        RETURNING user_id, github_id, login, name`, [row.user_id, row.login, row.name]))
    },
    async createSession(row) {
      check(exactRecord(row, session) && sessionHash(row.session_hash) && userId(row.user_id))
      const values = [row.user_id, row.session_hash, expiry(row.expires_at, 14 * 86400)]
      await forget('sessions')
      ok(await one(`INSERT INTO spool_browser.sessions (invitation_id, user_id, session_hash, expires_at)
        SELECT p.invitation_id, p.user_id, $7, $8 FROM spool_browser.owner_profile p
        JOIN allowed USING (invitation_id, github_id)
        WHERE p.user_id = $6 AND CAST($8 AS bigint) BETWEEN ${epoch} + 1 AND ${epoch} + 1209600
          AND $8 <= until_at RETURNING 1 AS ok`, values))
    },
    async sessionByHash(hash, nowMs) {
      if (!sessionHash(hash)) return null
      const at = seconds(nowMs)
      const row = await one(`SELECT s.user_id, s.session_hash, s.expires_at
        FROM spool_browser.sessions s JOIN spool_browser.owner_profile p USING (invitation_id, user_id)
        JOIN allowed USING (invitation_id, github_id)
        WHERE s.session_hash = $6 AND s.expires_at > $7 AND s.expires_at > ${epoch} AND s.expires_at <= until_at`, [hash, at])
      if (!row) return null
      check(exactRecord(row, session) && row.session_hash === hash && userId(row.user_id))
      const expires_at = end(row.expires_at)
      return expires_at > Math.max(at, current()) ? { ...row, expires_at } : null
    },
    // Only deletion may outlive withdrawal. An absent row still needs a confirmed scope.
    async deleteSession(hash) {
      check(sessionHash(hash))
      const row = await one(`DELETE FROM spool_browser.sessions
        WHERE invitation_id IN (SELECT invitation_id FROM allowed) AND session_hash = $6 RETURNING 1 AS ok`, [hash], true)
      ok(row ?? await one(`SELECT 1 AS ok FROM allowed WHERE NOT EXISTS (
        SELECT 1 FROM spool_browser.sessions WHERE invitation_id = $1 AND session_hash = $6)`, [hash], true))
    },
  })
}
