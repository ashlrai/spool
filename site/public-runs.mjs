// Optional anonymous aggregate for Ashlr's public Spool build only.
// A separately reviewed producer is required; no analytics or customer data is read.
const DAY = 86400_000
const MAX_DAYS = 3660
const MAX_BYTES = 512_000
const REPOSITORY = 'ashlrai/spool'
const SCOPE = 'ashlr_public_build'
const METRIC = 'distinct_observed_job_runs'
const EPOCH = 'ashlr-public-build-v1'
// Empty until the native identity/retention proof and public producer are reviewed.
export const approvedRunProducers = Object.freeze([])
const sha = value => typeof value === 'string' && /^[a-f0-9]{40}$/.test(value)
const exactKeys = (value, keys) => value && typeof value === 'object' && !Array.isArray(value) &&
  Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key))
const time = value => {
  if (typeof value !== 'string' || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/.test(value)) return NaN
  const at = Date.parse(value)
  return Number.isFinite(at) && new Date(at).toISOString().replace('.000Z', 'Z') === value ? at : NaN
}
const whole = n => n.toLocaleString('en-US')
const date = at => new Date(at).toISOString().slice(0, 10)
const stamp = at => new Date(at).toISOString().replace('.000Z', 'Z')
const day = at => Math.floor(at / DAY) * DAY
const count = n => Number.isSafeInteger(n) && n >= 0

// A receipt is a cumulative replacement snapshot, never a batch to add to
// previously published counts. An unknown/invalid receipt has no number.
// sourceCommit is the exact Git commit of the separate, authorized receipt
// branch. approvedProducers is a reviewed source-code SHA allowlist.
export function publicRunReceipt(raw, sourceCommit, approvedProducers, now = Date.now()) {
  if (typeof raw !== 'string' || raw.length > MAX_BYTES || !sha(sourceCommit) ||
      !Array.isArray(approvedProducers) || !approvedProducers.length) return null
  let value
  // A fraction can round to a safe integer, even zero. Check the original
  // token for every v1 number (version, total and daily counts).
  const integerToken = (_, n, context) =>
    typeof n === 'number' && !/^\d+$/.test(context.source) ? null : n
  try { value = JSON.parse(raw, integerToken) } catch { return null }
  if (!exactKeys(value, ['version','repository','scope','metric','consent_epoch','coverage_since_utc',
    'observed_through_utc','status','count','daily','source_code_commit','receipt_generated_at']) ||
    value.version !== 1 || value.repository !== REPOSITORY || value.scope !== SCOPE ||
    value.metric !== METRIC || value.consent_epoch !== EPOCH || value.status !== 'complete' ||
    !sha(value.source_code_commit) || !approvedProducers.includes(value.source_code_commit) ||
    !count(value.count) || !Array.isArray(value.daily)) return null
  const since = time(value.coverage_since_utc), through = time(value.observed_through_utc), made = time(value.receipt_generated_at)
  if (![since,through,made,now].every(Number.isFinite) || since >= through || through > made || made > now) return null
  const days = Math.floor((day(through - 1) - day(since)) / DAY) + 1
  if (days > MAX_DAYS || value.daily.length !== days) return null
  // JSON.parse silently overwrites duplicate keys. In v1 only keys can have
  // a closing quote followed by a colon, even when the key name is escaped.
  const dayKeys = ['day','count']
  if (raw.match(/"\s*:/g)?.length !== Object.keys(value).length + days * dayKeys.length) return null
  let total = 0
  for (const [i,row] of value.daily.entries()) {
    if (!exactKeys(row,dayKeys) || row.day !== date(day(since) + i * DAY) || !count(row.count)) return null
    total += row.count
    if (!Number.isSafeInteger(total)) return null
  }
  if (total !== value.count) return null
  // Return only validated fields, not the input blob or arbitrary metadata.
  return {since,through,made,count:total,daily:value.daily.map(row => ({day:row.day,count:row.count})),
    sourceCommit,sourceCode:value.source_code_commit,stale:now-through > 2*DAY}
}

export function runMarkdown(receipt) {
  const intro = '\n\n## Observed agent runs\n\n'
  const meaning = 'Each job counts once, on the UTC day of its first confirmed agent execution. Retries, handoffs and resumes stay with that job. Verified changes are counted separately.'
  if (!receipt) return '\n\nA qualified public total of distinct agent runs is not available yet. Historical runs are unknown, not zero; public landed-change counts are a different measure.\n'
  const source = 'https://github.com/ashlrai/spool/blob/' + receipt.sourceCommit + '/runs.json'
  const producer = 'https://github.com/ashlrai/spool/commit/' + receipt.sourceCode
  const recent = receipt.daily.slice(-30)
  const rows = recent.map(row => '| ' + row.day + ' | ' + whole(row.count) + ' |').join('\n')
  return intro + '**' + whole(receipt.count) + ' observed runs** in Ashlr’s public Spool build only.\n\n' +
    'Coverage: ' + stamp(receipt.since) + ' to ' + stamp(receipt.through) + ' (UTC, end excluded; edge days may be partial). ' +
    'Earlier runs are unknown. Receipt generated ' + stamp(receipt.made) + '.' +
    (receipt.stale ? ' This is an older receipt, not a current total.' : '') + '\n\n' +
    meaning + ' [Aggregate source](' + source + '), [Producer code](' + producer + ').\n\n' +
    (receipt.daily.length > recent.length ? 'The table shows the latest 30 covered UTC days; the linked receipt includes all days.\n\n' : '') +
    '| UTC day | First observed runs |\n| --- | ---: |\n' + rows + '\n'
}

export function runGraph(receipt) {
  if (!receipt) return ''
  const days = receipt.daily.length, highest = Math.max(1, receipt.count)
  let total = 0
  const points = receipt.daily.map((row,i) => {
    total += row.count
    return 'H' + (24 + (i+1)/days*552).toFixed(2) + 'V' + (156 - total/highest*132).toFixed(2)
  }).join('')
  const recent = receipt.daily.slice(-Math.min(30,days)), max = Math.max(1,...recent.map(row=>row.count))
  const bars = recent.map((row,i) => {
    const width = 552/recent.length, h = 108*row.count/max
    return '<rect x="' + (24+i*width).toFixed(2) + '" y="' + (132-h).toFixed(2) +
      '" width="' + Math.max(1,width-2).toFixed(2) + '" height="' + h.toFixed(2) + '"><title>' + row.day + ': ' + whole(row.count) + ' observed runs</title></rect>'
  }).join('')
  return '<figure class="run-curve"><svg viewBox="0 0 600 180" width="100%" role="img" aria-label="Cumulative observed runs, '+
    whole(receipt.count)+' by the dated cutoff; daily values below"><path d="M24 156H576" stroke="currentColor" opacity=".35" fill="none"/>'+
    '<path d="M24 156'+points+'" stroke="currentColor" stroke-width="3" fill="none" stroke-linejoin="round"/>'+
    '<text x="24" y="174" fill="currentColor" font-size="13">'+receipt.daily[0].day+'</text>'+
    '<text x="576" y="174" text-anchor="end" fill="currentColor" font-size="13">'+receipt.daily.at(-1).day+'</text></svg>'+
    '<figcaption>Cumulative observed runs since the qualified coverage boundary; no estimate for earlier history.</figcaption></figure>'+
    '<figure class="run-curve"><svg viewBox="0 0 600 156" width="100%" role="img" aria-label="Daily first observed runs for the latest '+recent.length+' UTC days; table below">'+
    '<path d="M24 132H576" stroke="currentColor" opacity=".35" fill="none"/><g fill="currentColor">'+bars+'</g>'+
    '<text x="24" y="150" fill="currentColor" font-size="13">'+recent[0].day+'</text>'+
    '<text x="576" y="150" text-anchor="end" fill="currentColor" font-size="13">'+recent.at(-1).day+'</text></svg>'+
    '<figcaption>Daily first confirmed executions for the latest '+recent.length+' UTC days. The table shows these days; the linked receipt contains all covered days.</figcaption></figure>'
}

export function decorateRunHtml(html, receipt) {
  const graph = runGraph(receipt)
  if (!graph) return html
  return html.replace(/<h2 id="observed-agent-runs"[^]*?<\/p>/, part => part + graph)
}
