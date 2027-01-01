/* The page about what is proven in this repository, from the numbers that
   `adapters/public_numbers.py` counted. Its words are Markdown like every other page,
   so people and agents read the same. The curve and the bars are made here too. */
import { pacePanel } from './pace.mjs'
import { downloadSnapshot } from './latest-numbers.mjs'

const REPO = 'https://github.com/ashlrai/spool'
const HOUR = 3600e3, DAY = 24 * HOUR, WEEK = 7 * DAY, MONDAY = 4 * DAY
const SHORT = { month: 'short', year: 'numeric' }

const whole = n => n.toLocaleString('en-US')
const some = (n, one, more = `${one}s`) => `${whole(n)} ${n === 1 ? one : more}`
const day = (at, more = { year: 'numeric' }) => new Date(at).toLocaleDateString('en-US', { month: 'long', day: 'numeric', ...more, timeZone: 'UTC' })
const hour = at => `${new Date(at).toISOString().slice(11, 16)} UTC`
const safe = text => text.replace(/[&<>"]/g, sign => `&#${sign.charCodeAt()};`)
const place = n => `${+n.toFixed(2)}%`

/** What came in on each day, or in each week once there are more than four. The newest comes first. */
function spans({ started_at, read_at, history }) {
  const start = Date.parse(started_at), weekly = Date.parse(read_at) - start > 4 * WEEK
  const [width, first] = weekly ? [WEEK, MONDAY] : [DAY, 0], ends = new Map()
  // What a moment shows had landed before it.
  for (const [at, all, proven] of history.rows) ends.set(Math.floor((Math.max(Date.parse(at) - 1, start) - first) / width), [all, proven])
  const rows = [...ends].map(([key, [all, proven]], i, list) => {
    const [before, sound] = list[i - 1]?.[1] ?? [0, 0]
    return [day(key * width + first, {}), all - before, proven - sound]
  })
  return { weekly, rows: rows.reverse().slice(0, 28) }
}

/** The totals belong to this build alone. A deleted package can lower the next count. */
export function downloads(n) {
  const d=downloadSnapshot(n),systems=['macOS','Linux','Windows']
  if(!d)return ''
  const at=d.observed_at,rows=systems.map(system=>d.platforms[system])
  const apps=rows.reduce((sum,row)=>sum+row.app,0),tools=rows.reduce((sum,row)=>sum+row.cli,0)
  return `
## Release downloads

**${some(d.total, 'file request')}** for the app and command line across stable [GitHub releases](${REPO}/releases), counted on ${day(at)} at ${hour(at)}.

| System | App | CLI |
| --- | --- | --- |
${systems.map((system, i) => `| ${system} | ${whole(rows[i].app)} | ${whole(rows[i].cli)} |`).join('\n')}
| **Total** | **${whole(apps)}** | **${whole(tools)}** |

Updates, repeat requests and automated downloads can all count. These numbers cannot tell us how many people installed Spool. Checksums, provenance and source archives are excluded. [How to read the count](../docs/numbers.md#release-downloads).
`
}

function downloadBlock(n){
  const d=downloadSnapshot(n)
  if(!d)return ''
  const systems=['macOS','Linux','Windows'],rows=systems.map(system=>d.platforms[system])
  const cell=value=>`<td data-download-cell>${whole(value)}</td>`
  return `<p><strong data-download-total>${some(d.total,'file request')}</strong> for the app and command line across stable <a href="${REPO}/releases">GitHub releases</a>.</p>
<p class="small"><span data-download-note>Dated build download receipt: </span><time data-download-at datetime="${d.observed_at}">${day(d.observed_at)} at ${hour(d.observed_at)}</time>.</p>
<div class="scroll"><table><thead><tr><th>System</th><th>App</th><th>CLI</th></tr></thead><tbody>
${systems.map((system,i)=>`<tr><th scope="row">${system}</th>${cell(rows[i].app)}${cell(rows[i].cli)}</tr>`).join('')}
<tr><th scope="row">Total</th>${cell(rows.reduce((sum,row)=>sum+row.app,0))}${cell(rows.reduce((sum,row)=>sum+row.cli,0))}</tr>
</tbody></table></div>
<p>Updates, repeat requests and automated downloads can all count. These numbers cannot tell us how many people installed Spool. Checksums, provenance and source archives are excluded. <a href="/docs/numbers#release-downloads">How to read the count</a>.</p>`
}

/** The page as Markdown. `at` is the commit that holds the numbers. */
export function tell(n, at) {
  const { weekly, rows } = spans(n), repo = n.repository, people = n.people.map(name => `[${name}](https://github.com/${name})`)
  const others = n.people_without_account, commit = n.commit.slice(0, 12)
  return `# ${whole(n.verified)} verified changes

This is the dated build snapshot. It was made from the count of ${day(n.read_at)} at ${hour(n.read_at)}. A change counts here when GitHub had run the checks on its pull request, and they had passed before it was merged. Spool began on ${day(n.started_at)}. Of ${some(n.changes, 'change')} since then, ${whole(n.verified)} can show that.

The repository schedules a count every 30 minutes; GitHub may run it later. You can get this snapshot [as JSON](https://spoolsf.com/numbers.json), and [the newest one](${REPO}/tree/numbers) is always on GitHub.

The headline, cumulative history, and reproducible commands describe that dated build snapshot. The landing pace panel below names its own receipt and may show a newer validated count without changing this snapshot.

## Count it yourself

You need no word of ours for this, only Git. This prints ${n.verified}, ${n.changes} and ${n.written_by_loop}: verified changes, all changes, and changes bearing the \`Spool-Job:\` marker from [Spool's own loop](../docs/improve.md). The marker is not a count of all agent-written changes.

\`\`\`sh
git clone https://github.com/${repo} && cd ${repo.split('/')[1]}
git show ${at}:verified.tsv | sed 1d | cut -f 1 |
  while read -r merge; do git rev-list --no-merges "$merge^1..$merge"; done | sort -u | wc -l
git rev-list --count --no-merges ${commit}
git rev-list --count --no-merges --grep '^Spool-Job: ' ${commit}
\`\`\`

[\`verified.tsv\`](${REPO}/blob/numbers/verified.tsv) names each merge that had passed, with its pull request and its checks. GitHub deletes checks after 90 days, so the list keeps what they said.

| What else GitHub shows | |
| --- | --- |
| Verified in the last 7 days | ${whole(n.last_7_days.verified)} of ${some(n.last_7_days.changes, 'change')} |
| From writing to landing | ${n.minutes_to_land < 180 ? some(n.minutes_to_land, 'minute') : `${Math.round(n.minutes_to_land / 60)} hours`} or less for half of them |
| [Releases](${REPO}/releases) | ${whole(n.releases)} |

A check proves what it checks and nothing else, so this says how Spool is built, not that every change is good. [Each definition](../docs/numbers.md) is written down, with what it leaves out.

${downloads(n)}
## Who wrote them

A commit names the agents that worked on it. Some name two, and some name none.

| Agent | Changes |
| --- | --- |
${n.agents.map(({ name, changes }) => `| ${name} | ${whole(changes)} |`).join('\n')}

GitHub lists ${people.length === 1 ? 'one person' : `${whole(people.length)} people`} beside them: ${people.join(', ')}${others ? `, and ${whole(others)} without an account it knows` : ''}.

${n.lent.length ? `These people [lent an agent](../docs/contribute.md) to Spool, and this is what landed of its work:

| Who | Agent | Verified changes |
| --- | --- | --- |
${n.lent.map(({ login, agents, changes }) => `| [${login}](https://github.com/${login}) | ${agents.join(', ')} | ${whole(changes)} |`).join('\n')}`
    : `Your agent can stand here too. [Lend it to Spool](../docs/contribute.md) for an hour, and what lands of its work counts under your name on GitHub.`}

## Who likes it

${Number.isSafeInteger(n.stars) && n.stars >= 0 ? `${some(n.stars, 'GitHub star')} in the dated count` : 'GitHub star count unavailable'}. [Star Spool on GitHub](${REPO}) if you want others to find it.

${n.projects_with_topic ? `${some(n.projects_with_topic, 'project says', 'projects say')} that Spool works on it` : 'No project has said yet that Spool works on it'}. Spool sends nothing home, so we only know what somebody wants to be known: give your project [the topic \`built-with-spool\`](https://github.com/topics/built-with-spool) on GitHub, and it counts here.

## ${weekly ? 'Week by week' : 'Day by day'}

| ${weekly ? 'Week from' : 'Day'} | Changes | Verified |
| --- | --- | --- |
${rows.map(([name, all, proven]) => `| ${name} | ${whole(all)} | ${whole(proven)} |`).join('\n')}

## The same for your project

\`\`\`sh
spool numbers
\`\`\`

This counts all of it in a clone of any project on GitHub, also one that never used Spool. \`spool numbers --publish\` keeps the proof and makes [a picture for your README](../docs/numbers.md#show-them-in-your-readme).
`
}

/** Up to four round numbers on the way to the top. */
function steps(most) {
  const size = Math.max(1, 10 ** Math.floor(Math.log10(most / 2))), step = [1, 2, 5, 10].map(n => n * size).find(step => most / step < 5)
  return Array.from({ length: Math.ceil(most / step) - 1 }, (_, i) => (i + 1) * step)
}

/** A thread for each column of the history, the last one in front. Everything stands at a part of
    the width or height, so no script is needed. Each moment says its numbers under the pointer. */
function curve(rows, threads, about, says) {
  const [start, end] = [rows[0], rows.at(-1)].map(([at]) => Date.parse(at)), most = Math.max(1, ...threads.flatMap(({ column }) => rows.map(row => row[column])))
  const x = at => (Date.parse(at) - start) / Math.max(end - start, 1) * 100, y = n => 100 - n / most * 100
  const path = column => 'M' + rows.map(row => `${x(row[0]).toFixed(2)} ${y(row[column]).toFixed(2)}`).join('L')
  const front = threads.at(-1).column
  return `<figure class="curve">
<svg role="img" aria-label="${safe(about)}">
${steps(most).map(n => `<line class="step-line" x1="0" x2="100%" y1="${place(y(n))}" y2="${place(y(n))}"/><text class="count" x="0" y="${place(y(n))}" dy="-7">${whole(n)}</text>`).join('')}
<svg class="wound" viewBox="0 0 100 100" preserveAspectRatio="none" width="100%" height="100%"><path class="under" d="${path(front)}V100H0Z"/>${threads.map(({ column, name }) => `<path class="${name}" d="${path(column)}"/>`).join('')}</svg>
<circle class="end" cx="100%" cy="${place(y(rows.at(-1)[front]))}" r="12"/>
${threads.map(({ column, label, name }) => `<text class="label ${name}" x="100%" y="${place(y(rows.at(-1)[column]))}" dx="24" dy="${column === front ? 8 : -12}">${safe(label)}</text>`).join('')}
${rows.map((row, i) => {
    const [from, to] = [rows[i - 1] ?? row, rows[i + 1] ?? row].map(other => (x(row[0]) + x(other[0])) / 2)
    return `<g class="at"><rect x="${place(from)}" width="${place(to - from)}" height="100%"/><line x1="${place(x(row[0]))}" x2="${place(x(row[0]))}" y1="0" y2="100%"/><circle cx="${place(x(row[0]))}" cy="${place(y(row[front]))}" r="6"/><text x="0" y="0" dy="-22">${safe(says(row))}</text></g>`
  }).join('')}
</svg>
<p class="small">${[rows[0], rows.at(-1)].map(([at]) => `<time datetime="${at.slice(0, 10)}">${day(at, SHORT)}</time>`).join(' ')}</p>
</figure>`
}

// Only the sampled repository count series is a truthful historical trend.
export function starSeries(n) {
  const h=n.star_history, rows=h?.rows
  const utc=at=>typeof at==='string'&&/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(at)&&Number.isFinite(Date.parse(at))&&new Date(at).toISOString().replace('.000Z','Z')===at
  const count=value=>Number.isSafeInteger(value)&&value>=0
  if(h?.kind!=='observed_github_counts'||!utc(h.observed_at)||!utc(n.read_at)||Date.parse(h.observed_at)<Date.parse(n.read_at)||
    Date.parse(h.observed_at)>Date.parse(n.read_at)+20*60*1000||!count(h.count)||h.count!==n.stars||
    !Array.isArray(rows)||rows.length<1||rows.length>256)return null
  let last=''
  for(const row of rows){
    if(!Array.isArray(row)||row.length!==2||!utc(row[0])||!count(row[1])||row[0].slice(0,10)<=last)return null
    last=row[0].slice(0,10)
  }
  if(rows.at(-1)[0]!==h.observed_at||rows.at(-1)[1]!==h.count)return null
  return h
}

export function starChart(n) {
  const h=starSeries(n)
  if(!h)return ''
  const rows=h.rows
  const observed=`${day(h.observed_at)} at ${hour(h.observed_at)}`
  const note='<p class="small">Latest observed GitHub count per UTC day. Missing days are not measured; stars can be removed. No earlier totals are inferred.</p>'
  const table=`<details><summary>Observed star counts</summary><table><thead><tr><th scope="col">Observed UTC</th><th scope="col">Stars</th></tr></thead><tbody>${rows.map(([at,c])=>`<tr><td><time datetime="${at}">${day(at)} at ${hour(at)}</time></td><td>${whole(c)}</td></tr>`).join('')}</tbody></table></details>`
  const graphic=rows.length>1?curve(rows,[{column:1,name:'proven',label:some(h.count,'star')}],
    `${some(h.count,'GitHub star')} observed ${observed}. Sampled counts; stars may be removed.`,
    ([at,c])=>`${day(at)} at ${hour(at)}: ${some(c,'star')}`):''
  return `<p>${some(h.count,'GitHub star')} observed ${observed}.</p>${graphic}${note}${table}`
}

/** The page for people: the same text in sections, with the curve below its first words and the agents
    as bars. `markOf` makes the picture of an agent's mark. */
export function draw(n, html, markOf) {
  const rows = n.history.rows, lastDay = rows.at(-1)[0].slice(0, 10)
  // The final reading can follow midnight on the same UTC day.
  const shared = rows.at(-2)?.[0].startsWith(lastDay)
  const moment = at => n.history.step === 'hour' || (shared && at.startsWith(lastDay))
    ? `${day(at, { month: 'short' })}, ${hour(at)}` : day(at, SHORT)
  const known = n.verified_since && day(n.verified_since) !== day(n.started_at)
    ? ` GitHub first checked a change that landed on ${day(n.verified_since)}. What came before counts as not verified.` : ''
  const thread = curve(rows, [{ column: 1, name: 'all', label: `${whole(n.changes)} in all` }, { column: 2, name: 'proven', label: `${whole(n.verified)} verified` }],
    `${whole(n.verified)} of ${whole(n.changes)} changes were verified by ${day(n.read_at)} at ${hour(n.read_at)}. Cumulative change counts follow the chart.`,
    ([at, all, proven]) => `${moment(at)}: ${whole(proven)} of ${whole(all)} verified`)
  const counts = `<details class="totals"><summary>Cumulative change counts</summary>
<div class="scroll"><table aria-label="Cumulative change counts"><thead><tr><th scope="col">As of (UTC)</th><th scope="col">Changes</th><th scope="col">Verified</th></tr></thead>
<tbody>${rows.slice().reverse().map(([at, all, proven]) =>
    `<tr><th scope="row">${day(at, SHORT)} ${new Date(at).toISOString().slice(11, 19)}</th><td>${whole(all)}</td><td>${whole(proven)}</td></tr>`).join('')}</tbody></table></div></details>`
  const stars = starChart(n)
  const most = Math.max(...n.agents.map(({ changes }) => changes))
  const bars = `<ul class="makers">${n.agents.map(({ id, name, changes }) =>
    `<li>${markOf(id)}<b>${safe(name)}</b><svg aria-hidden="true"><rect width="${place(changes / most * 100)}" height="100%" rx="6"/></svg><span>${whole(changes)}</span></li>`).join('')}</ul>`
  const [top, ...sections] = html.split(/(?=<h2 )/)
  const parts = sections.map(part => part.replace(/^(<h2 id="(.*?)".*?<\/h2>)([^]*)$/, (_, title, id, text) => {
    if (id === 'release-downloads') return `<section data-downloads>${title}<div>${downloadBlock(n)}</div></section>`
    if (id === 'who-wrote-them') text = text.replace(/<div class="scroll">[^]*?<\/table><\/div>/, () => bars)
    if (id === 'who-likes-it') text = text.replace('</p>', () => `</p>${stars}`)
    return `<section>${title}<div>${text}</div></section>`
  }))
  return `<div class="hero">${top.replace(/<h1>([\d,]+)/, '<h1><span>$1</span>').replace('</p>', () => `</p>
</div>${thread}<div class="hero">
<p class="small">The thick thread is what a check has proven, the thin one every change.${known}</p>${counts}`)}</div>${pacePanel(n)}${parts.join('\n')}`
}

/** One line for the first page, with the thread as small as a word. */
export function line(n) {
  const rows = n.history.rows, start = Date.parse(rows[0][0]), end = Date.parse(n.read_at)
  const path = rows.map(([at, , proven]) => `${((Date.parse(at) - start) / Math.max(end - start, 1) * 60 + 3).toFixed(1)} ${(19 - proven / Math.max(n.verified, 1) * 14).toFixed(1)}`).join('L')
  const label = `${whole(n.verified)} verified changes`
  return `<a href="/numbers" data-latest-curve title="Count of ${day(n.read_at)} at ${hour(n.read_at)}" aria-label="${label}, count of ${day(n.read_at)} at ${hour(n.read_at)}"><svg aria-hidden="true" width="70" height="24" viewBox="0 0 70 24"><path d="M${path}"/><circle cx="63" cy="5" r="5"/></svg><span data-latest-label>${label}</span></a>`
}

/** What there is without numbers, for example in a copy of the repository without that branch. */
export const NOTHING = `# Verified changes

This copy of the website was made without the numbers of Spool. [The newest count](${REPO}/tree/numbers) is always on GitHub, and [this is how it is made](../docs/numbers.md).
`
