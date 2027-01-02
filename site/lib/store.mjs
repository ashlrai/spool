/** Account store: any Postgres, and Neon over HTTPS. Tests use memory. */
import { readFileSync } from 'node:fs'
import { sha256 } from './cloud.mjs'
import { postgres } from './postgres.mjs'

// Vercel gives a function only the files whose names it can read here. With a name that
// a loop puts together, no function would start.
const schema = [new URL('../cloud/schema.sql', import.meta.url), new URL('../cloud/auth.sql', import.meta.url)]

/** Each statement with the table that it is about, in order, and whether it closes that table to others. */
function statements() {
  return schema.flatMap(file => readFileSync(file, 'utf8').split(/;\s*(?:\n|$)/))
    .map(part => part.replace(/--.*$/gm, '').trim()).filter(Boolean)
    .map(text => ({ text, table: /^(?:create table(?: if not exists)?|alter table|create policy \w+ on) (\w+)/i.exec(text)?.[1], closes: /enable row level security$/i.test(text), adds: /add column if not exists (\w+)/i.exec(text)?.[1] }))
}

/** The tables with their columns, and whether each keeps its rows to whoever owns it. Supabase shows all others to anybody with its public key. */
const THERE = `SELECT relname AS name, relrowsecurity AS closed, (
    SELECT string_agg(attname, ' ') FROM pg_attribute WHERE attrelid = pg_class.oid AND attnum > 0
  ) AS columns FROM pg_class
  WHERE relkind = 'r' AND relnamespace = current_schema()::text::regnamespace`
const DAY = 24 * 3600_000

// Postgres returns bigint columns as strings.
const meterKey = ({ user_id, meter, period, sequence }) => JSON.stringify([user_id, meter, period, Number(sequence)])

/** Check repeats against both the batch and the records already stored. */
function newMeters(records, stored) {
  const fresh = new Map()
  for (const row of records) {
    const key = meterKey(row)
    const previous = stored.get(key) ?? fresh.get(key)
    if (!previous) fresh.set(key, row)
    else if (Number(previous.units) !== row.units) return null
  }
  return fresh
}

function memory() {
  const users = new Map(), byGithub = new Map(), sessions = new Map()
  const meters = new Map()
  const oauth = new Map(), codes = new Map(), byUserCode = new Map()
  const entitlements = new Map(), caps = new Map(), billing = new Map(), turns = new Map(), factories = new Map(), events = new Set(), limits = new Map()
  const installations = new Map(), leases = new Map(), beats = new Map(), checkpoints = new Map(), grants = new Map()
  const alive = (row, now) => row && row.expires_at > Math.floor(now / 1000)
  return {
    async ready() {},
    async userByGithub(githubId) { return byGithub.get(String(githubId)) ?? null },
    async userById(id) { return users.get(id) ?? null },
    async upsertUser(user) {
      const found = byGithub.get(String(user.github_id))
      const row = found
        ? { ...found, login: user.login, name: user.name }
        : { user_id: user.user_id, github_id: String(user.github_id), login: user.login, name: user.name }
      users.set(row.user_id, row); byGithub.set(row.github_id, row)
      return row
    },
    async createSession(row) { sessions.set(row.session_hash, row) },
    async sessionByHash(hash, now) {
      const row = sessions.get(hash)
      if (!alive(row, now)) { sessions.delete(hash); return null }
      return row
    },
    async deleteSession(hash) { sessions.delete(hash) },
    async signOutAll(userId) {
      for (const rows of [sessions, installations, codes]) {
        for (const [hash, row] of rows) if (row.user_id === userId) rows.delete(hash)
      }
    },
    async saveOauth(row) { oauth.set(row.state, row) },
    async takeOauth(state, now) {
      const row = oauth.get(state)
      oauth.delete(state)
      return alive(row, now) ? row : null
    },
    async createDevice(row) { codes.set(row.device_hash, row); byUserCode.set(row.user_code, row.device_hash) },
    async deviceByHash(hash, now) {
      const row = codes.get(hash)
      return alive(row, now) ? row : null
    },
    async deviceByUserCode(code, now) {
      const hash = byUserCode.get(code)
      return hash ? this.deviceByHash(hash, now) : null
    },
    async approveDevice(hash, userId) {
      const row = codes.get(hash)
      if (!row || row.status !== 'pending') return false
      row.status = 'approved'; row.user_id = userId
      return true
    },
    async consumeDevice(hash) {
      const row = codes.get(hash)
      if (!row || row.status !== 'approved') return null
      row.status = 'consumed'; row.expires_at = Math.floor(Date.now() / 1000) + 60
      return row
    },
    async hitLimit(bucket, windowStart) {
      const key = bucket + ':' + windowStart
      const count = (limits.get(key) ?? 0) + 1
      limits.set(key, count)
      return count
    },
    async entitlement(userId) {
      const row = entitlements.get(userId)
      const pay = billing.get(userId) ?? {}
      return row ? { ...row, ...pay } : (pay.stripe_customer_id ? { user_id: userId, plan: '', status: 'none', ...pay } : null)
    },
    async saveEntitlement(row) {
      const last = turns.get(row.stripe_subscription_id) ?? { at: 0, ended: false }
      if (!row.ended && (last.ended || row.at < last.at)) return
      turns.set(row.stripe_subscription_id, { at: Math.max(row.at ?? 0, last.at), ended: Boolean(row.ended) })
      entitlements.set(row.user_id, { user_id: row.user_id, plan: row.plan, status: row.status, until_at: row.until_at ?? 0, interval: row.interval ?? '', seats: row.seats ?? 0 })
      billing.set(row.user_id, { stripe_customer_id: row.stripe_customer_id ?? null, stripe_subscription_id: row.stripe_subscription_id ?? null })
    },
    async keepCustomer(userId, customerId, gone = null) {
      const row = billing.get(userId) ?? {}
      const kept = row.stripe_customer_id && row.stripe_customer_id !== gone ? row.stripe_customer_id : customerId
      billing.set(userId, { ...row, stripe_customer_id: kept })
      return kept
    },
    async entitlementByCustomer(customerId) {
      const userId = [...billing.entries()].find(([, row]) => row.stripe_customer_id === customerId)?.[0]
      return userId ? this.entitlement(userId) : null
    },
    async ownCap(userId) { return caps.get(userId) ?? null },
    async saveCap(userId, cents) {
      if (cents === null) caps.delete(userId)
      else caps.set(userId, cents)
    },
    async factories(userId) {
      const beat = row => beats.get(row.user_id + ':' + row.factory_id) ?? 0
      const own = [...factories.values()].filter(row => row.user_id === userId)
      return own.sort((a, b) => beat(b) - beat(a))
    },
    async addFactory(row) {
      if ([...factories.values()].some(other => other.factory_id === row.factory_id && other.user_id !== row.user_id)) return false
      factories.set(row.user_id + ':' + row.factory_id, row)
      return true
    },
    async dropFactory(userId, factoryId) {
      const key = userId + ':' + factoryId
      for (const rows of [leases, beats, checkpoints]) rows.delete(key)
      return factories.delete(key)
    },
    async usage(userId, name) {
      if (name === 'factories') return (await this.factories(userId)).length
      return 0
    },
    async recordUsage(records) {
      if (records.some(row => !users.has(row.user_id))) return { error: 'unknown_user' }
      const fresh = newMeters(records, meters)
      if (!fresh) return { error: 'conflict' }
      for (const [key, row] of fresh) meters.set(key, { ...row })
      return { inserted: fresh.size, duplicates: records.length - fresh.size }
    },
    async meterTotals(userId, period) {
      const totals = {}
      for (const row of meters.values()) {
        if (row.user_id !== userId || row.period !== period) continue
        totals[row.meter] = (totals[row.meter] ?? 0) + row.units
      }
      return totals
    },
    async hasEvent(id) { return events.has(id) },
    async takeEvent(id) {
      if (events.has(id)) return false
      events.add(id)
      return true
    },
    async saveInstallation(row) { installations.set(row.token_hash, row) },
    async installationByToken(hash) { return installations.get(hash) ?? null },
    async dropInstallation(hash) { installations.delete(hash) },
    async lease(userId, factoryId) { return leases.get(userId + ':' + factoryId) ?? null },
    async takeLease(row) {
      const key = row.user_id + ':' + row.factory_id
      if (leases.has(key) && row.epoch <= leases.get(key).epoch) return false
      leases.set(key, row)
      return true
    },
    async beat(userId, factoryId) { beats.set(userId + ':' + factoryId, Date.now()) },
    async saveCheckpoint(row, base = null) {
      const key = row.user_id + ':' + row.factory_id
      if (base !== null && (!checkpoints.has(key) || sha256(checkpoints.get(key).body) !== base)) return false
      checkpoints.set(key, row)
      return true
    },
    async checkpointOf(userId, factoryId) { return checkpoints.get(userId + ':' + factoryId) ?? null },
    async saveGrant(row) { grants.set(row.grant_id, row) },
    async dropGrant(userId, grantId) { return grants.get(grantId)?.user_id === userId && grants.delete(grantId) },
    async grants(userId) { return [...grants.values()].filter(row => row.user_id === userId) },
  }
}

// Keep HTTP transport confined to documented Neon database host shapes.
// The serverless driver's default password-authenticated endpoint replaces
// the first label *and its dot* with api., retaining the region/cell suffix.
const neonRegions = {
  aws: new Set(['us-east-1', 'us-east-2', 'us-west-2', 'eu-central-1', 'eu-west-2', 'ap-southeast-1', 'ap-southeast-2', 'sa-east-1']),
  azure: new Set(['eastus2', 'westus3', 'gwc']), // Existing regions, deprecated for new projects.
}
function neonUrl(host) {
  const labels = host.split('.')
  if (host.length > 253 || labels.some(label => label.length > 63 || !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label))) return null
  const [name, ...suffix] = labels
  if (name !== 'api' && !name.startsWith('ep-')) return null
  if (suffix.length !== 4 && !(suffix.length === 5 && /^c-[0-9]+$/.test(suffix[0]))) return null
  const [region, provider, domain, tld] = suffix.slice(-4)
  if (domain !== 'neon' || tld !== 'tech' || !Object.hasOwn(neonRegions, provider) || !neonRegions[provider].has(region)) return null
  return `https://api.${suffix.join('.')}/sql`
}

function neon(databaseUrl, endpoint, fetcher) {
  return async (text, params = []) => {
    const response = await fetcher(endpoint, {
      method: 'POST', redirect: 'error',
      headers: { 'Content-Type': 'application/json', 'Neon-Connection-String': databaseUrl },
      body: JSON.stringify({ query: text, params }),
    })
    if (!response.ok) throw new Error('store')
    const body = await response.json()
    return body.rows ?? []
  }
}

/** Only Neon answers over HTTPS. All others, such as the pooled URL of Supabase, speak Postgres. */
const isNeon = host => host === 'neon.tech' || host === 'neon.tech.' || host.endsWith('.neon.tech') || host.endsWith('.neon.tech.')

const meterRows = `jsonb_to_recordset($1::jsonb) AS batch(
  user_id text, meter text, period text, sequence bigint, units bigint)`

function tables(query) {
  let ready
  const one = async (text, params) => (await query(text, params))[0] ?? null
  const seconds = now => Math.floor(now / 1000)
  /** What is over says nothing to anybody. It goes when something of its kind comes. */
  const forget = table => query(`DELETE FROM ${table} WHERE expires_at <= $1`, [seconds(Date.now())])
  return {
    /** Make the tables that are missing, and close those that are not. A new process asks once, and most find nothing to do. */
    async ready() {
      ready ??= (async () => {
        const there = new Map((await query(THERE)).map(row => [row.name, row]))
        for (const { text, table, closes, adds } of statements()) {
          if (!there.has(table) || adds && !there.get(table).columns.split(' ').includes(adds)) await query(text)
          else if (closes && !there.get(table).closed) {
            // Only its owner may do that. Everybody else can go on without it.
            try { await query(text) } catch (error) {
              console.error(`The table ${table} may show its rows to others:`, error.code ?? 'no reason given')
            }
          }
        }
      })()
      // The next request tries again.
      try { await ready } catch (error) { ready = undefined; throw error }
    },
    userByGithub: githubId => one('SELECT * FROM users WHERE github_id = $1', [githubId]),
    userById: id => one('SELECT * FROM users WHERE user_id = $1', [id]),
    async upsertUser(user) {
      await query(
        `INSERT INTO users (user_id, github_id, login, name) VALUES ($1, $2, $3, $4)
         ON CONFLICT (github_id) DO UPDATE SET login = EXCLUDED.login, name = EXCLUDED.name`,
        [user.user_id, user.github_id, user.login, user.name],
      )
      return this.userByGithub(user.github_id)
    },
    async createSession(row) {
      await forget('sessions')
      await query(
        'INSERT INTO sessions (user_id, session_hash, expires_at) VALUES ($1, $2, $3)',
        [row.user_id, row.session_hash, row.expires_at],
      )
    },
    sessionByHash: (hash, now) => one(
      'SELECT * FROM sessions WHERE session_hash = $1 AND expires_at > $2',
      [hash, seconds(now)],
    ),
    deleteSession: hash => query('DELETE FROM sessions WHERE session_hash = $1', [hash]),
    /** Every browser and computer, and each code that somebody could still take a sign-in for. */
    signOutAll: userId => query(
      `WITH browsers AS (DELETE FROM sessions WHERE user_id = $1), computers AS (DELETE FROM devices WHERE user_id = $1)
       DELETE FROM login_codes WHERE user_id = $1`,
      [userId],
    ),
    async saveOauth(row) {
      await forget('oauth_states')
      await query(
        'INSERT INTO oauth_states (state, verifier, next, expires_at) VALUES ($1, $2, $3, $4)',
        [row.state, row.verifier, row.next, row.expires_at],
      )
    },
    takeOauth: (state, now) => one(
      'DELETE FROM oauth_states WHERE state = $1 AND expires_at > $2 RETURNING *',
      [state, seconds(now)],
    ),
    async createDevice(row) {
      await forget('login_codes')
      await query(
        'INSERT INTO login_codes (device_hash, user_code, status, expires_at) VALUES ($1, $2, $3, $4)',
        [row.device_hash, row.user_code, row.status, row.expires_at],
      )
    },
    deviceByHash: (hash, now) => one(
      'SELECT * FROM login_codes WHERE device_hash = $1 AND expires_at > $2',
      [hash, seconds(now)],
    ),
    deviceByUserCode: (code, now) => one(
      'SELECT * FROM login_codes WHERE user_code = $1 AND expires_at > $2',
      [code, seconds(now)],
    ),
    async approveDevice(hash, userId) {
      const rows = await query(
        `UPDATE login_codes SET status = 'approved', user_id = $2
         WHERE device_hash = $1 AND status = 'pending' RETURNING device_hash`,
        [hash, userId],
      )
      return rows.length === 1
    },
    /** Whoever takes the code first gets it. It is over a minute later. */
    consumeDevice: hash => one(
      `UPDATE login_codes SET status = 'consumed', expires_at = $2 WHERE device_hash = $1 AND status = 'approved' RETURNING *`,
      [hash, seconds(Date.now()) + 60],
    ),
    async hitLimit(bucket, windowStart) {
      const row = await one(
        `INSERT INTO rate_limits (bucket, window_start, count) VALUES ($1, $2, 1)
         ON CONFLICT (bucket, window_start) DO UPDATE SET count = rate_limits.count + 1
         RETURNING count`,
        [bucket, windowStart],
      )
      // A bucket can hold an address, so it stays no longer than anybody counts with it.
      if (row.count === 1) await query('DELETE FROM rate_limits WHERE window_start < $1', [windowStart - DAY])
      return row.count
    },
    async entitlement(userId) {
      const row = await one('SELECT * FROM entitlements WHERE user_id = $1', [userId])
      const pay = await one('SELECT * FROM billing_customers WHERE user_id = $1', [userId])
      return row || pay ? { user_id: userId, plan: '', status: 'none', ...row, ...pay } : null
    },
    /** Nothing changes if something later about the same subscription is saved already, or its end. `at` says
     * when it happened, `ended` that this is the end. One statement, so of two that come at once the later one counts. */
    saveEntitlement: row => query(
      `WITH turn AS (
         INSERT INTO subscription_events (subscription_id, created_at, ended) VALUES ($1, $2, $12)
         ON CONFLICT (subscription_id) DO UPDATE SET created_at = GREATEST(subscription_events.created_at, EXCLUDED.created_at), ended = EXCLUDED.ended
           WHERE EXCLUDED.ended OR NOT subscription_events.ended AND ($3 OR subscription_events.created_at <= EXCLUDED.created_at)
         RETURNING subscription_id
       ), bought AS (
         INSERT INTO entitlements (user_id, plan, status, until_at, interval, seats)
         SELECT $4, $5, $6, $7::bigint, $8, $11::bigint FROM turn
         ON CONFLICT (user_id) DO UPDATE SET plan = EXCLUDED.plan, status = EXCLUDED.status,
           until_at = EXCLUDED.until_at, interval = EXCLUDED.interval, seats = EXCLUDED.seats
       )
       INSERT INTO billing_customers (user_id, stripe_customer_id, stripe_subscription_id)
       SELECT $4, $9, $10 FROM turn
       ON CONFLICT (user_id) DO UPDATE SET stripe_customer_id = EXCLUDED.stripe_customer_id,
         stripe_subscription_id = EXCLUDED.stripe_subscription_id`,
      [
        row.stripe_subscription_id ?? '', row.at ?? 0, row.at === undefined,
        row.user_id, row.plan, row.status, row.until_at ?? 0, row.interval ?? '',
        row.stripe_customer_id ?? null, row.stripe_subscription_id ?? null, row.seats ?? 0, row.ended ?? false,
      ],
    ),
    /** The customer of an account from now on. If it has one already, that one stays, unless it is the one that is gone. */
    async keepCustomer(userId, customerId, gone = null) {
      const row = await one(
        `INSERT INTO billing_customers (user_id, stripe_customer_id) VALUES ($1, $2)
         ON CONFLICT (user_id) DO UPDATE SET stripe_customer_id = COALESCE(NULLIF(billing_customers.stripe_customer_id, $3), EXCLUDED.stripe_customer_id)
         RETURNING stripe_customer_id`,
        [userId, customerId, gone],
      )
      return row.stripe_customer_id
    },
    async entitlementByCustomer(customerId) {
      const pay = await one('SELECT * FROM billing_customers WHERE stripe_customer_id = $1', [customerId])
      return pay ? this.entitlement(pay.user_id) : null
    },
    /** The most that a month may cost on top of the plan, in cents, if the customer set it. */
    async ownCap(userId) {
      const row = await one('SELECT cents FROM spend_caps WHERE user_id = $1', [userId])
      return row && Number(row.cents)
    },
    saveCap: (userId, cents) => cents === null
      ? query('DELETE FROM spend_caps WHERE user_id = $1', [userId])
      : query('INSERT INTO spend_caps (user_id, cents) VALUES ($1, $2::bigint) ON CONFLICT (user_id) DO UPDATE SET cents = EXCLUDED.cents', [userId, cents]),
    /** The one that was at work last comes first. */
    factories: userId => query(
      `SELECT factory_id, pool_sha256 FROM factories LEFT JOIN heartbeats USING (user_id, factory_id)
       WHERE user_id = $1 ORDER BY beat_at DESC NULLS LAST, factory_id`,
      [userId],
    ),
    /** Whether it is this user's now. One that somebody else linked stays with them. */
    async addFactory(row) {
      const rows = await query(
        `INSERT INTO factories (user_id, factory_id, pool_sha256)
         SELECT $1, $2, $3 WHERE NOT EXISTS (SELECT 1 FROM factories WHERE factory_id = $2 AND user_id <> $1)
         ON CONFLICT (user_id, factory_id) DO UPDATE SET pool_sha256 = EXCLUDED.pool_sha256 RETURNING factory_id`,
        [row.user_id, row.factory_id, row.pool_sha256 ?? ''],
      )
      return rows.length === 1
    },
    /** Whether it was this user's. What it saved goes with it. Its meters stay, because they are on a bill. */
    async dropFactory(userId, factoryId) {
      const own = 'WHERE user_id = $1 AND factory_id = $2'
      const rows = await query(
        `WITH lease AS (DELETE FROM leases ${own}), beat AS (DELETE FROM heartbeats ${own}), saved AS (DELETE FROM checkpoints ${own})
         DELETE FROM factories ${own} RETURNING factory_id`,
        [userId, factoryId],
      )
      return rows.length === 1
    },
    async usage(userId, name) {
      if (name !== 'factories') return 0
      const row = await one('SELECT COUNT(*)::int AS n FROM factories WHERE user_id = $1', [userId])
      return row?.n ?? 0
    },
    async recordUsage(records) {
      const batch = JSON.stringify(records)
      let attempted, failure
      for (;;) {
        const stored = await query(
          `SELECT batch.user_id, batch.meter, batch.period, batch.sequence, meters.units, users.user_id AS known
           FROM ${meterRows}
           LEFT JOIN users USING (user_id)
           LEFT JOIN meters USING (user_id, meter, period, sequence)
           WHERE users.user_id IS NULL OR meters.units IS NOT NULL`,
          [batch],
        )
        if (stored.some(row => !row.known)) return { error: 'unknown_user' }
        const fresh = newMeters(records, new Map(stored.map(row => [meterKey(row), row])))
        if (!fresh) return { error: 'conflict' }
        if (failure && fresh.size >= attempted) throw failure
        if (!fresh.size) return { inserted: 0, duplicates: records.length }
        // One INSERT rolls back the whole batch if another writer wins a key.
        // Recheck on a fresh snapshot and retry only if fewer rows remain.
        attempted = fresh.size
        try {
          await query(
            `INSERT INTO meters (user_id, meter, period, sequence, units)
             SELECT user_id, meter, period, sequence, units FROM ${meterRows}
             ORDER BY user_id, meter, period, sequence`,
            [JSON.stringify([...fresh.values()])],
          )
          return { inserted: fresh.size, duplicates: records.length - fresh.size }
        } catch (error) { failure = error }
      }
    },
    async meterTotals(userId, period) {
      const rows = await query(
        'SELECT meter, SUM(units) AS used FROM meters WHERE user_id = $1 AND period = $2 GROUP BY meter',
        [userId, period],
      )
      return Object.fromEntries(rows.map(row => [row.meter, Number(row.used)]))
    },
    hasEvent: async id => Boolean(await one('SELECT id FROM webhook_events WHERE id = $1', [id])),
    async takeEvent(id) {
      const rows = await query(
        'INSERT INTO webhook_events (id, received_at) VALUES ($1, $2) ON CONFLICT DO NOTHING RETURNING id',
        [id, Math.floor(Date.now() / 1000)],
      )
      return rows.length === 1
    },
    saveInstallation: row => query(
      `INSERT INTO devices (user_id, installation_id, token_hash) VALUES ($1, $2, $3)
       ON CONFLICT (user_id, installation_id) DO UPDATE SET token_hash = EXCLUDED.token_hash`,
      [row.user_id, row.installation_id, row.token_hash],
    ),
    installationByToken: hash => one('SELECT * FROM devices WHERE token_hash = $1', [hash]),
    dropInstallation: hash => query('DELETE FROM devices WHERE token_hash = $1', [hash]),
    lease: (userId, factoryId) => one('SELECT * FROM leases WHERE user_id = $1 AND factory_id = $2', [userId, factoryId]),
    /** Whether this epoch is new. One statement, so of two that ask at once only one gets it. */
    async takeLease(row) {
      const rows = await query(
        `INSERT INTO leases (user_id, factory_id, holder, epoch) VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id, factory_id) DO UPDATE SET holder = EXCLUDED.holder, epoch = EXCLUDED.epoch
         WHERE leases.epoch < EXCLUDED.epoch RETURNING epoch`,
        [row.user_id, row.factory_id, row.holder, row.epoch],
      )
      return rows.length === 1
    },
    beat: (userId, factoryId) => query(
      `INSERT INTO heartbeats (user_id, factory_id, beat_at) VALUES ($1, $2, $3)
       ON CONFLICT (user_id, factory_id) DO UPDATE SET beat_at = EXCLUDED.beat_at`,
      [userId, factoryId, Math.floor(Date.now() / 1000)],
    ),
    /** Whether it is kept. With a `base` it only follows the one that has this hash, in one statement, so of two
     * that come at once the second is too late. */
    async saveCheckpoint(row, base = null) {
      const what = [row.user_id, row.factory_id, row.body]
      const rows = await (base === null ? query(
        `INSERT INTO checkpoints (user_id, factory_id, body) VALUES ($1, $2, $3)
         ON CONFLICT (user_id, factory_id) DO UPDATE SET body = EXCLUDED.body RETURNING factory_id`,
        what,
      ) : query(
        `UPDATE checkpoints SET body = $3 WHERE user_id = $1 AND factory_id = $2
         AND encode(sha256(convert_to(body, 'UTF8')), 'hex') = $4 RETURNING factory_id`,
        [...what, base],
      ))
      return rows.length === 1
    },
    checkpointOf: (userId, factoryId) => one(
      'SELECT user_id, factory_id, body FROM checkpoints WHERE user_id = $1 AND factory_id = $2',
      [userId, factoryId],
    ),
    saveGrant: row => query(
      'INSERT INTO grants (user_id, grant_id, ciphertext, scope, name) VALUES ($1, $2, $3, $4, $5)',
      [row.user_id, row.grant_id, row.ciphertext, row.scope, row.name],
    ),
    /** Whether it was this user's. */
    async dropGrant(userId, grantId) {
      const rows = await query('DELETE FROM grants WHERE user_id = $1 AND grant_id = $2 RETURNING grant_id', [userId, grantId])
      return rows.length === 1
    },
    grants: userId => query('SELECT user_id, grant_id, ciphertext, scope, name FROM grants WHERE user_id = $1 ORDER BY grant_id', [userId]),
  }
}

/** Each request opens the store. All of one process get the same, so it looks for its tables once. */
const opened = new WeakMap()

export function openStore({ env = process.env, fetcher = fetch, store } = {}) {
  if (store) return store
  if (env.SPOOL_TEST_STORE === 'memory') return memory()
  const url = env.DATABASE_URL
  if (typeof url !== 'string' || !/^postgres(ql)?:\/\//.test(url)) return null
  let host
  try { host = new URL(url.replace(/^postgres(ql)?:/, 'https:')).hostname } catch { return null }
  const neonHost = isNeon(host)
  const endpoint = neonHost ? neonUrl(host) : null
  if (neonHost && !endpoint) return null
  const known = opened.get(fetcher) ?? new Map()
  opened.set(fetcher, known)
  if (!known.has(url)) known.set(url, tables(neonHost ? neon(url, endpoint, fetcher) : postgres(url, { ca: env.DATABASE_CA })))
  return known.get(url)
}

export { memory as memoryStore }
