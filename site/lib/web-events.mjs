/** Inactive, pure first-party website count contract. No client, route, storage,
 * network, logs or enrollment. Counts are events, never people or installs.
 * Before activation: review consent and DNT/GPC at the actual client, enforced
 * edge rate/size/deadline controls, CDN/access log privacy, durable counter
 * consistency and retention, and small-cell suppression of any shared reports.
 * Do not join with GitHub counters, product runtime data or billing identities.
 */
const pages = new Set(['home', 'docs', 'download', 'pricing', 'numbers'])
const platforms = new Set(['mac', 'windows', 'linux', 'other', 'unknown'])
const sources = new Set(['direct', 'github', 'search', 'social', 'other', 'unknown'])
const events = new Set(['page_group', 'download_cta'])
const maxBytes = 256
const maxCells = 630
const maxPerMinute = 1200
const maxCount = 1_000_000
const decoder = new TextDecoder('utf-8', {fatal: true})

/** Only the trusted operator's reviewed release labels; none supplied by a visitor.
 * Accept a fixed v1 positional tuple, never any object or custom property.
 */
function releaseSet(releases) {
  if (!Array.isArray(releases) || releases.length > 3 ||
      new Set(releases).size !== releases.length ||
      !releases.every(label => typeof label === 'string' && label === label.trim() && /^v\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(label))) {
    throw new TypeError('invalid release catalog')
  }
  return new Set(['unknown', ...releases])
}

function decode(bytes, releases) {
  if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > maxBytes) return {error: 'body'}
  let row
  try { row = JSON.parse(decoder.decode(bytes)) } catch { return {error: 'body'} }
  if (!Array.isArray(row) || row.length !== 6) return {error: 'schema'}
  const [version, event, page, platform, release, source] = row
  if (version !== 1 || !events.has(event) || !pages.has(page) ||
      !platforms.has(platform) || !releases.has(release) || !sources.has(source) ||
      (event === 'download_cta' && page === 'numbers') ||
      (event === 'page_group' && release !== 'unknown')) return {error: 'schema'}
  return {dimensions: row.slice(1)}
}

/** A finite in-memory UTC-day model, for review and tests only. The privacy
 * decision and clock come from a trusted caller, not the event payload.
 * Missing consent or privacy assessment means no collection, even rejection
 * counts. The global minute ceiling is a local resource bound, NOT abuse
 * protection or per-user rate limiting. Excess attempts are not considered.
 */
export function websiteEvents({enabled = false, releases = [], clock = Date.now} = {}) {
  const allowed = releaseSet(releases)
  let day = null, minute = null, attempts = 0, accepted = 0, perMinute = 0, last = -1
  const cells = new Map()
  const rejected = {body: 0, schema: 0, capacity: 0}
  function refuse(reason) {
    rejected[reason]++
    return reason
  }
  return {
    record(bytes, privacy) {
      const {consent, dnt, gpc} = privacy ?? {}
      if (enabled !== true || consent !== true || dnt !== false || gpc !== false) return 'not_collected'
      let now
      try { now = clock() } catch { return 'clock_unavailable' }
      if (!Number.isSafeInteger(now) || now < 0 || now > 253402300799999 || now < last) return 'clock_unavailable'
      last = now
      const next = new Date(now).toISOString().slice(0, 10)
      if (next !== day) {
        day = next; cells.clear(); attempts = 0; accepted = 0
        for (const reason of Object.keys(rejected)) rejected[reason] = 0
      }
      const currentMinute = Math.floor(now / 60_000)
      if (currentMinute !== minute) { minute = currentMinute; perMinute = 0 }
      if (perMinute >= maxPerMinute) return 'rate_limited'
      perMinute++; attempts++
      const decoded = decode(bytes, allowed)
      if (decoded.error) return refuse(decoded.error)
      const key = JSON.stringify(decoded.dimensions)
      const count = cells.get(key) ?? 0
      if ((!count && cells.size >= maxCells) || count >= maxCount) return refuse('capacity')
      cells.set(key, count + 1); accepted++
      return 'counted'
    },
    /** Accepted equals sum of counts, and attempts equals accepted plus the
     * bounded rejection-code counts. This is private operational evidence. */
    snapshot() {
      return {day, attempts, accepted, rejected: {...rejected},
        counts: [...cells].map(([key, count]) => ({dimensions: JSON.parse(key), count}))}
    },
  }
}
