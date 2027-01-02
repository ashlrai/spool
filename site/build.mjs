/* Makes the website in `out`: the page with the newest downloads, every page of
   `docs`, all of it again as Markdown for agents, and the lists that search
   engines read. Vercel runs this before it publishes. It needs Node and nothing
   installed. Run `node site/build.mjs FOLDER` to look at the result, or with a file
   of numbers after it, for others than those that GitHub counted last. */
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { cpSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, posix } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse, plain } from '../desktop/src/markdown.mjs'
import { card } from './card.mjs'
import { NOTHING, draw, line, tell } from './numbers.mjs'
import { overnight } from './overnight.mjs'
import { project, starSnapshot } from './latest-numbers.mjs'
import { persistentReceipts } from './persistent-receipts.mjs'
import { factoryIllustration } from './factory-illustration.mjs'
import contactForm from './contact-form.mjs'
import { html as pricingHtml, load as loadPricing } from './pricing.mjs'
import { approvedRunProducers, publicRunReceipt, runMarkdown, decorateRunHtml } from './public-runs.mjs'

const ROOT = fileURLToPath(new URL('..', import.meta.url))
const OUT = process.argv[2] ?? join(ROOT, 'site/out')
const SITE = 'https://spoolsf.com'
// A published Atom ID stays the same when the feed moves to a new address.
const FEED_ID = 'https://spool.ashlr.ai/changelog'
const REPO = 'https://github.com/ashlrai/spool'

const read = name => readFileSync(join(ROOT, name), 'utf8')
function write(name, text) {
  mkdirSync(dirname(join(OUT, name)), { recursive: true })
  writeFileSync(join(OUT, name), text)
}
const git = (...words) => {
  try {
    return execFileSync('git', words, { cwd: ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], maxBuffer: 2 ** 28 }).trim()
  } catch { return '' }
}
const safe = text => text.replace(/[&<>"]/g, sign => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[sign])
/** Puts each value where its name stands. A name without a value stops the build. */
const fill = (text, values) => text.replace(/\{\{([\w -]+)\}\}/g, (_, name) => {
  if (values[name] === undefined) throw new Error(`Nothing to put in place of {{${name}}}`)
  return values[name]
})

/* What only the history can tell: when a page changed. Vercel brings the last few
   commits, so get the others. */
const changed = {}
if (process.env.VERCEL && git('rev-parse', '--is-shallow-repository') === 'true') git('fetch', '--quiet', '--unshallow', REPO, 'HEAD')
if (git('rev-parse', '--is-shallow-repository') === 'false') {
  let day
  for (const line of git('log', '--no-merges', '--name-only', '--format=@%cs').split('\n')) {
    if (line[0] === '@') day = line.slice(1)
    else changed[line] ??= day
  }
}

/* What a page needs to look right has its content in its name. So a page never gets the script of
   another version, and a browser keeps the file as long as it likes. */
const named = (name, text = read(`site/${name}`)) => {
  const to = name.replace('.', `.${createHash('sha256').update(text).digest('hex').slice(0, 8)}.`)
  write(to, text)
  return `/${to}`
}
// The preview uses only the captured artwork. Keep the renderer and transport out of the site.
const { orbit, loop, tabs } = JSON.parse(read('site/phone-example.json'))
const files = {
  styles: named('site.css'), script: named('site.js'), story: named('story.js'),
  'phone preview': named('phone-preview.js', read('site/phone-preview.js') + `\npreviewPhone(${JSON.stringify({ loop, tabs })})\n`),
  'phone style': named('phone-preview.css', read('site/phone-preview.css') + '\n' + orbit + '\n'),
}

/* What is proven, as GitHub counted it last. That stands on a branch of its own. */
const NUMBERS = 'site/numbers.md', COUNTED = 'refs/remotes/origin/numbers'
if (process.env.VERCEL) git('fetch', '--quiet', '--depth=1', REPO, `+refs/heads/numbers:${COUNTED}`)
const counted = process.argv[3] ? readFileSync(process.argv[3], 'utf8') : git('show', `${COUNTED}:numbers.json`)
const numbers = counted && JSON.parse(counted), proof = numbers ? tell(numbers, git('rev-parse', '--verify', '--quiet', '--short=12', COUNTED) || 'origin/numbers') : NOTHING
if (numbers) {
  changed[NUMBERS] = numbers.read_at.slice(0, 10)
  write('numbers.json', counted)
}

/* The distinct public run count is separate from the Git/CI numbers branch.
   Its reviewed producer is not yet qualified, so no read or fetch happens
   until the explicit allowlist is populated. No local factory is accessed. */
let publicRuns = null
if (approvedRunProducers.length) {
  const RUNS = 'refs/remotes/origin/public-runs'
  if (process.env.VERCEL) git('fetch', '--quiet', '--depth=1', REPO, `+refs/heads/public-runs:${RUNS}`)
  const sourceCommit = git('rev-parse', '--verify', RUNS)
  const bytes = sourceCommit ? Number(git('cat-file', '-s', `${sourceCommit}:runs.json`)) : 0
  if (Number.isSafeInteger(bytes) && bytes > 0 && bytes <= 512_000)
    publicRuns = publicRunReceipt(git('show', `${sourceCommit}:runs.json`), sourceCommit, approvedRunProducers)
}

/* The changelog up to the version that people can get. A newer one is in the file
   while its packages are built. */
const release = JSON.parse(read('site/release.json')), CHANGELOG = 'CHANGELOG.md'
const long = date => new Date(date).toLocaleDateString('en-US', { month: 'long', day: 'numeric', year: 'numeric', timeZone: 'UTC' })
const [lead, ...versions] = read(CHANGELOG).split(/^(?=## v)/m)
const newest = Math.max(0, versions.findIndex(text => text.startsWith(`## v${release.version} `)))
const source = file => file === CHANGELOG ? lead + versions.slice(newest, newest + 30).join('') : file === NUMBERS ? proof + runMarkdown(publicRuns) : read(file)

/* Every page: the Markdown it is made from, its address and its place in the list. */
const SKILL = 'skills/spool/SKILL.md', skillAt = '/.well-known/agent-skills/spool/SKILL.md'
const list = parse(read('docs/README.md')).find(block => block.type === 'table').rows.slice(1).map(([subject, links]) => ({
  subject: plain(subject),
  pages: links.filter(node => node.type === 'link').map(node => ({ file: `docs/${node.to}`, name: plain(node.children) })),
}))
const pages = new Map([
  ['README.md', '/'], ['site/agents.md', '/agents'], ['site/contact.md', '/contact'], ['site/pricing.md', '/pricing'], ['site/account.md', '/account'], ['site/account-device.md', '/account/device'], ['site/cloud-device.md', '/cloud/device'], ['site/connect.md', '/connect'], [NUMBERS, '/numbers'], [CHANGELOG, '/changelog'], ['docs', '/docs'], ['docs/README.md', '/docs'],
  ...list.flatMap(({ pages }) => pages.map(({ file }) => [file, `/${file.slice(0, -3)}`])),
])

/** What the website has of its own folder as it is. */
const kept = name => !/^\.|\.(mjs|json|md|js|css|sql)$|^(out|api|lib|cloud|index\.html|404\.html|account\.html|account-device\.html|cloud-device\.html)$/.test(name)

/** Where a link in a file of the repository leads on the website. What is not here is on GitHub,
    also the parts of the README, because the first page has others. */
function place(link, from, markdown = false) {
  // The changelog links to the pages of each version. Here they are as they are today.
  if (from === CHANGELOG) link = link.replace(/^https:.*\/blob\/v[\d.]+\/(docs\/[^#]+)/, (all, file) => pages.has(file) ? file : all)
  if (/^[a-z]+:/.test(link)) return link
  const [path, part] = link.split('#')
  const file = path ? posix.join(posix.dirname(from), path) : from
  const here = markdown && file === SKILL ? skillAt
    : file === 'README.md' && part && !markdown ? null
    : pages.get(file) ?? (/^site\//.test(file) && kept(file.slice(5)) ? file.slice(4) : /^docs\/images\//.test(file) ? `/${file}` : null)
  return (here ?? `${REPO}/blob/main/${file}`) + (part ? `#${part}` : '')
}
/** The same for Markdown, which may be read far from here. */
function away(link, from) {
  const to = place(link, from, true)
  if (to[0] !== '/') return to
  const [path, part] = to.split('#')
  return SITE + (path === '/' ? '/index' : path) + (path.includes('.') ? '' : '.md') + (part ? `#${part}` : '')
}

/* Pictures are written as HTML, one for light and one for dark. */
const PICTURE = /^<picture>\n(?:.*\n)*?<\/picture>$/gm

/** A page for people. @returns {{ title: string, about: string, parts: string[][], body: string }} */
function toHtml(file) {
  const names = {}, parts = []
  const id = text => {
    const name = text.toLowerCase().replace(/[^\p{L}\p{N}_ -]/gu, '').trim().replace(/ /g, '-')
    names[name] = (names[name] ?? -1) + 1
    return names[name] ? `${name}-${names[name]}` : name
  }
  const line = nodes => nodes.map(node =>
    typeof node === 'string' ? safe(node)
      : node.type === 'break' ? '\n'
      : node.type === 'code' ? `<code>${safe(node.text).replace(/[\\/]\b/g, '$&<wbr>')}</code>` // A path may go on in the next line.
      : node.type === 'link' ? `<a href="${safe(place(node.to, file))}">${line(node.children)}</a>`
      : `<${node.type}>${line(node.children)}</${node.type}>`).join('')
  const row = (cells, tag, first = '', anchor = '') => `<tr${anchor}>${cells.map((cell, i) => `<${tag}>${i === 0 ? first : ''}${line(cell)}</${tag.slice(0, 2)}>`).join('')}</tr>`
  const html = blocks => blocks.map(block => {
    if (block.type === 'heading') {
      const name = id(plain(block.text))
      if (block.level === 2) parts.push([name, plain(block.text)])
      return block.level === 1 ? `<h1>${line(block.text)}</h1>`
        : `<h${block.level} id="${name}"><a href="#${name}">${line(block.text)}</a></h${block.level}>`
    }
    if (block.type === 'paragraph') return `<p>${line(block.text)}</p>`
    if (block.type === 'code') {
      const typed = !block.info || block.info === 'sh', text = safe(block.text)
      return `<div class="${typed ? 'copy"><pre' : 'code"><pre tabindex="0"'}><code>${typed ? text.replace(/\S*-\S*/g, '<span>$&</span>') : text}</code></pre></div>`
    }
    if (block.type === 'quote') return `<blockquote>${html(block.blocks)}</blockquote>`
    if (block.type === 'table') {
      // In the provider guide, existing adapter IDs choose the same marks as the front page.
      const labels = block.rows[0].map(plain).join('|')
      const column = file !== 'docs/providers.md' ? -1 : labels === 'Agent|Name|Tried here' ? 1 : labels === 'You have|--track|--connect|It also needs' ? 2 : -1
      const bodyRow = cells => {
        const id = cells[column]?.find(node => node.type === 'code')?.text
        const agent = id && table.find(one => one.id === id)
        const mark = file === 'docs/providers.md' && labels === 'Gateway|--model'
          ? others.models.find(one => one.name === plain(cells[0]))?.mark : agent?.mark
        const icon = mark ? logo(mark) + ' ' : ''
        if (column !== 1 || !agent) return row(cells, 'td', icon)
        // A visitor can arrive below the table heading. Link the ID to setup and spell out the evidence.
        const setup = { type: 'link', to: id === 'cursor' ? '#grok-build' : '#use-any-other-agent', children: cells[1] }
        const status = agent.tried ? `Job completed with ${agent.tried}.` : 'No job recorded.'
        return row([cells[0], [setup], [status]], 'td', icon, ` id="agent-${safe(id)}"`)
      }
      return `<div class="scroll"><table><thead>${row(block.rows[0], 'th scope="col"')}</thead><tbody>${block.rows.slice(1).map(bodyRow).join('')}</tbody></table></div>`
    }
    if (block.type === 'list') {
      const tag = block.start === null ? 'ul' : 'ol'
      const items = block.items.map(({ blocks }) =>
        `<li>${blocks.length === 1 && blocks[0].type === 'paragraph' ? line(blocks[0].text) : html(blocks)}</li>`)
      return `<${tag}${block.start > 1 ? ` start="${block.start}"` : ''}>${items.join('')}</${tag}>`
    }
    return '<hr>'
  }).join('\n')
  const text = source(file), pictures = text.match(PICTURE) ?? []
  const body = text.split(PICTURE).map((part, i) => html(parse(part)) + (pictures[i] ?? '')
    .replace(/(src|srcset)="([^"]+)"/g, (_, name, to) => `${name}="${place(to, file)}"`)
    .replace(/^[^]* src="([^"]+)[^]*$/, (html, src) => `<a class="shot" href="${src}">${html.replace('<img', '<img loading="lazy"')}</a>`)).join('\n')
  const blocks = parse(text)
  let about = ''
  for (const sentence of plain(blocks.find(block => block.type === 'paragraph').text).split(/(?<=[.?]) /)) {
    if (about && (about.length + sentence.length > 180 || sentence.endsWith(':'))) break
    about += (about && ' ') + sentence
  }
  return { title: plain(blocks[0].text), about, parts, body }
}

/** The same page for agents. Every link and picture has its full address. */
function toMarkdown(file) {
  let text = source(file).replace(PICTURE, html =>
    `![${html.match(/alt="([^"]*)"/)[1]}](${html.match(/<img[^>]* src="([^"]*)"/)[1]})`)
  // Keep the names and their links in the text-only README.
  if (file === 'README.md') text = text.replace(/<img src="site\/images\/tool-[\w-]+\.svg" alt="([^"]+)"[^>]*>/g, '$1')
  return `> Every page of Spool: ${SITE}/llms.txt\n\n` + text.split(/(^ *```[^]*?^ *```$|`[^`]+`)/m).map((part, i) =>
    i % 2 ? part : part.replace(/\]\(([^)\s]+)\)/g, (_, to) => `](${away(to, file)})`)).join('')
}

const apps = Object.entries(release.apps), sizes = apps.map(([, { size }]) => Math.round(size / 1e6))
const night = overnight()
write('images/overnight.svg', night.svg)
const stars = starSnapshot(numbers)
const facts = {
  ...files,
  'night landed': night.landed, 'night verified': night.verified, 'night receipt': night.receipt,
  'night hours': night.hours, 'night prs': night.prs, 'night pr hours': night.prHours, 'night marked': night.marked, 'night marked hours': night.markedHours,
  version: release.version,
  day: long(release.date),
  sizes: `${Math.min(...sizes)} to ${Math.max(...sizes)} MB`,
  ...Object.fromEntries(apps.map(([target, { url }]) => [target, url])),
  // A Mac app comes as a disk image. Older releases have only a zip.
  'macos first': (apps[0][1].url.endsWith('.dmg') ? 'Open it and drag Spool into Applications. ' : 'Unzip it and move Spool to Applications. ') + (release.notarized
    ? 'macOS asks once whether you want to open it.'
    : `Apple has not checked this app, so macOS stops it once: open Spool, click <b>Done</b>, then <a href="https://support.apple.com/en-us/102445">Open Anyway</a> in System Settings, under Privacy &amp; Security.`),
  written: numbers
    ? `Spool builds itself, with people steering. <a href="/numbers" data-latest-total>${numbers.verified.toLocaleString('en-US')} of ${numbers.changes.toLocaleString('en-US')} changes passed their checks before landing</a> in the count of <time data-latest-at datetime="${safe(numbers.read_at)}">${long(numbers.read_at)} at ${new Date(numbers.read_at).toISOString().slice(11, 16)} UTC</time>. <a href="${REPO}/blob/numbers/numbers.json">Latest public count</a>.`
    : `Spool builds itself, with people steering. This build has no count. <a href="${REPO}/blob/numbers/numbers.json">Latest public count</a>.`,
  proven: numbers ? line(numbers) : '<a href="/numbers">What a check has proven</a>',
  'star total': `<span class="star-total" data-latest-star-total${stars ? '' : ' hidden'}>${stars ? stars.count.toLocaleString('en-US') + (stars.count === 1 ? ' star' : ' stars') : ''}</span>`,
  'star date': stars ? `Counted <time data-latest-star-at datetime="${safe(stars.observed_at)}">${long(stars.observed_at)} at ${new Date(stars.observed_at).toISOString().slice(11, 16)} UTC</time>` : 'Star count unavailable.',
}

const made = { '@type': 'Organization', '@id': `${SITE}/#maker`, name: 'Ashlr', url: 'https://ashlr.ai/', sameAs: ['https://github.com/ashlrai'] }
const about = 'Spool runs Claude Code, Codex, Grok, Devin, Gemini and local models as one team that checks its own work. A free, open-source software factory.'
const data = [
  { '@type': 'WebSite', '@id': `${SITE}/#site`, name: 'Spool', alternateName: ['Ashlr Spool', 'spoolsf.com'], url: `${SITE}/`, publisher: { '@id': made['@id'] } },
  made,
  {
    '@type': 'SoftwareApplication', '@id': `${SITE}/#spool`, name: 'Spool', description: about, url: `${SITE}/`, image: `${SITE}/og.png`,
    applicationCategory: 'DeveloperApplication', operatingSystem: 'macOS, Windows, Linux',
    softwareVersion: release.version, dateModified: release.date, releaseNotes: `${SITE}/changelog#v${release.version}`,
    downloadUrl: apps.map(([, { url }]) => url), softwareHelp: { '@type': 'CreativeWork', url: `${SITE}/docs` },
    isAccessibleForFree: true, offers: { '@type': 'Offer', price: 0, priceCurrency: 'USD' }, license: `${REPO}/blob/main/LICENSE`,
    publisher: { '@id': made['@id'] }, sameAs: [REPO],
    keywords: ['software factory', 'coding agents', 'agent orchestration', 'multi-agent', 'Claude Code', 'Codex', 'MCP', 'open source'],
  },
  { '@type': 'SoftwareSourceCode', name: 'Spool', codeRepository: REPO, programmingLanguage: ['Rust', 'Python', 'TypeScript'], license: `${REPO}/blob/main/LICENSE`, targetProduct: { '@id': `${SITE}/#spool` } },
]
const graph = nodes => JSON.stringify({ '@context': 'https://schema.org', '@graph': nodes }).replace(/</g, '\\u003c')

/* What Spool works with, for the front page and for llms.txt. Coding agents come from the table it
   starts them by. Those without a `kind` have an adapter of their own, and `tried` says that
   another one did a job. */
const table = JSON.parse(read('adapters/agents.json')), others = JSON.parse(read('adapters/works.json'))
const agents = table.filter(({ program }, i, all) => program && i === all.findIndex(one => one.program === program))
// One that Spool can start itself, such as OpenClaw, stands with those and not twice.
const alone = table.filter(({ kind, name }) => kind === 'persistent' && !agents.some(one => one.name === name))
const finished = agents.filter(({ kind, tried }) => !kind || tried)
const setups = agents.filter(({ kind, tried }) => kind && !tried)
const receipts = persistentReceipts(read('docs/persistent-agents.md'), table.filter(({ kind }) => kind === 'persistent').map(({ name }) => name), REPO)
// These are distinct connections in the same renamed product family, not new adapter IDs.
const grokLabels = { grok: 'Grok Build TUI', cursor: 'Grok Build ACP' }
// The workbench registry also drives the app's path recognition. Keep guide-only
// examples in the site so they cannot register a new workspace or worker.
const workspaces = JSON.parse(read('adapters/workbenches.json'))
const examples = JSON.parse(read('site/workspace-examples.json'))
const agentExamples = JSON.parse(read('site/agent-examples.json'))
const works = [
  ['Coding agents', `The first ${finished.length} of these have finished jobs here. The rest use named setups or documented interfaces.`,
    [...finished, ...setups].map(({ id, name, mark, kind, tried }) => ({ name: Object.hasOwn(grokLabels, id) ? grokLabels[id] : name, mark, grokFamily: Object.hasOwn(grokLabels, id), former: id === 'cursor' ? 'Formerly Cursor.' : '', ...kind ? {
      how: `${id === 'cursor' ? 'Formerly Cursor. ' : ''}${tried ? 'Has finished jobs here.' : 'No completed job recorded here.'} \`--connect ${id} --project FOLDER\``, page: 'docs/providers.md#use-any-other-agent', anchor: `agent-${id}`,
    } : { how: `Has finished jobs here. Spool reads what is left of its plan. \`--connect ${id}\``, page: `docs/providers.md#${name.toLowerCase().replaceAll(' ', '-')}` } })).concat(agentExamples)],
  ['Persistent agents', `${alone.length} persistent agents listed. ${alone.filter(({ name }) => receipts.has(name)).length} have a contribution recorded here.`,
    alone.map(({ name, mark, needs }) => ({ name, mark, status: receipts.has(name) ? 'Contribution recorded' : 'Contribution not yet recorded', how: `${needs}.`, page: 'docs/persistent-agents.md#what-each-one-needs' }))],
  ['Apps for many agents', 'Continue from a reviewed Git commit.',
    [...workspaces.map(({ name, mark, folder }) => ({ name, mark, status: 'Recognized workspace', how: `Recognized workspace folder: \`${folder}\`. Choose a project and connect a coding agent.`, page: 'docs/apps-many-agents.md#recognized-workspaces' })),
      ...examples.map(row => ({ ...row, status: 'Independent tool' }))], 'workspaces'],
  ['Models', 'Model services, gateways, local and cloud compute.', others.models],
  ['Chat', 'Check usage or pause work. You choose whether it can start jobs or ask the leader.', others.chat, 'chat'],
  ['Where it runs', 'Paid private beta.',
    [{ name: 'Spool Cloud', mark: 'spool', how: 'Sign in with GitHub if invited.', page: 'docs/hosted.md#spool-cloud' }, ...others.places], 'hosts'],
  ['Work requests', 'Choose which requests become jobs.', others.requests, 'requests'],
]
// The app says which marks have one color. Those turn white in the dark.
const mono = new Set([...read('desktop/src/brands/catalog.ts').matchAll(/^  '?([\w-]+)'?: 'mono',/gm)].map(([, mark]) => mark))
const logo = (mark, grid = false) => {
  if (['google-colab','prime-agent','trae-cn','zcode','nvidia','ante','codebuff','freebuff','mimo'].includes(mark)) {
    const raster = id => write(`marks/${id}.png`, readFileSync(join(ROOT, `desktop/public/brands/${id}.png`)))
    raster(mark)
    if (mark === 'nvidia') {
      raster('nvidia-dark')
      return '<picture><source media="(prefers-color-scheme:dark)" srcset="/marks/nvidia-dark.png"><img src="/marks/nvidia.png" alt="" loading="lazy"></picture>'
    }
    return `<img src="/marks/${mark}.png" alt=""${grid ? '' : ' width="28" height="28"'} loading="lazy">`
  }
  // The website uses the maker's exact current figure, not the old traced mark.
  const src = mark === 'instinct' ? '/images/instinct.webp' : `/marks/${mark}.svg`
  write(`marks/${mark}.svg`, read(`desktop/public/brands/${mark}.svg`))

  if (mark === 'autohand') {
    write('marks/autohand-dark.svg', read('desktop/public/brands/autohand-dark.svg'))
    return '<picture><source media="(prefers-color-scheme:dark)" srcset="/marks/autohand-dark.svg"><img src="/marks/autohand.svg" alt="" loading="lazy"></picture>'
  }
  return `<img${mono.has(mark) ? ' class="ink"' : ''} src="${src}" alt=""${grid ? '' : ' width="28" height="28"'} loading="lazy">`
}
// The example vault diagram needs one mark outside the provider cards.
write('marks/supabase.svg', read('desktop/public/brands/supabase.svg'))
function worksRow({ name, mark, file, how, page, anchor, grokFamily, former, documented }, kind) {
  // HTML can jump to a single catalog row. Markdown links to the setup instructions.
  const href = place(anchor ? page.split('#')[0] + '#' + anchor : page, '')
  const css = grokFamily ? ' class="grok-family"' : kind === 'persistent' ? ' class="persistent-agent"' : ''
  // Compact grids never show a tooltip. Give those links their description directly.
  const compact = documented || kind && kind !== 'persistent'
  const description = documented ? (name === 'Codebuff' || name === 'Freebuff' ? 'Workspace guide' : 'Interface guide') : compact ? how.replaceAll('`', '') : former
  const more = description ? ` aria-description="${safe(description)}"` : ''
  const icon = file ? `<img src="/images/workspaces/${file}" alt="" loading="lazy">` : logo(mark, true)
  const tip = compact ? '' : `<span class="work-tip">${safe(how).replace(/`([^`]+)`/g, '<code>$1</code>')}</span>`
  return `<li><a href="${href}"${css}${more}>${icon}${safe(name)}${tip}</a></li>`
}
// The homepage groups persistent agents by what they are. The guide and llms.txt keep
// the separate evidence of which agents contributed; a place here is not that claim.
const persistentHome = 'One shared list of work, even when an agent lives in its own app. Each joins in the way its maker supports.'
const sections = []
for (const [name, about, rows, kind] of works) {
  const persistent = name === 'Persistent agents'
  const list = kind ? ` class="compact ${kind}" aria-label="${name}"` : name === 'Coding agents' ? ' class="coding" aria-label="Coding agents"' : ''
  const links = rows.map(row => worksRow(row, persistent ? 'persistent' : kind)).join('')
  const homeAbout = name === 'Coding agents' ? 'Workers and interface guides.' : about
  const contact = kind === 'hosts' ? ' <a href="/contact?topic=spool-cloud">Request access</a>. <a href="/pricing">Pricing</a>. <a href="/account">Sign in</a> if invited.' : ''
  sections.push(`<section><div><h3>${name}</h3><p>${persistent ? persistentHome : homeAbout}${contact}</p></div><ul${list}>${links}</ul></section>`)
}
facts['works with'] = sections.join('\n      ')

/** Writes a page, its Markdown and the picture that stands beside a link to it.
    The first page, without its middle, is the frame of all others. */
// Drop the template's indentation before tags, not its separating newlines.
// Raw-text/whitespace-sensitive elements keep their bytes; substituted content is untouched.
const frame = read('site/index.html')
  .replace(/<(pre|textarea|script|style|svg)\b[^]*?<\/\1>|^ +(?=<(?!\/?main\b))/gmi, (text, raw) => raw ? text : '')
  // Adjacent block tags need no formatting whitespace. Keep all inline/raw text.
  .replace(/<(pre|textarea|script|style|svg)\b[^]*?<\/\1>|>\n(?=<\/?(?:section|div|p|h[1-6]|li|ul|ol|thead|tbody|tr|td|th|details|summary|figure|figcaption|header|footer|nav|aside|article|dl|dt|dd)\b)/gmi, (text, raw) => raw ? text : '>')
  .replace(/<!--[^]*?-->/g, ''), map = []
const factory = factoryIllustration(JSON.parse(read('site/factory-loop.json')))
for (const id of factory.marks) write(`marks/${id}.svg`, read(`desktop/public/brands/${id}.svg`))
facts['factory illustration'] = factory.figure
facts['factory sidebar'] = factory.sidebar
function page(file, address, { title, about, nodes, main, words, article = true }) {
  const name = address === '/' ? 'index' : address.slice(1), picture = words ? `/cards/${name}.png` : '/og.png'
  if (words) write(picture, card(words))
  if (article && words && file !== 'docs/README.md' && file !== CHANGELOG) nodes.push({
    '@type': 'TechArticle', headline: words, description: about, url: SITE + address, image: SITE + picture, inLanguage: 'en',
    ...changed[file] && { dateModified: changed[file] }, author: made, publisher: { '@id': made['@id'] }, about: { '@id': `${SITE}/#spool` },
  })
  write(`${name}.html`, fill(main ? frame.replace(/<main[^]*<\/main>/, () => main) : frame, {
    ...facts, title: safe(title), about: safe(about), address: SITE + address, markdown: `/${name}.md`, data: graph(nodes), picture: SITE + picture,
    'picture says': words ? `${safe(words)}, in Spool’s letters above its endless loop.` : 'Every tool in one loop. Beside it, the agents at work as beads on an endless loop. Below, spools of thread show what is left of each plan.',
  }))
  write(`${name}.md`, toMarkdown(file))
  map.push({ address, day: changed[file] })
}

// Static build data remains authoritative without JavaScript. Only the two
// public count pages have a lightweight same-origin freshness client.
function attachLatest(name) {
  if (!numbers && name !== 'index') return
  const receipt = numbers && { version: numbers.version, repository: numbers.repository, branch: numbers.branch,
    commit: numbers.commit, started_at: numbers.started_at, read_at: numbers.read_at, changes: numbers.changes, verified: numbers.verified,
    history: numbers.history && { step: numbers.history.step, rows: numbers.history.rows.map(([at,all,verified]) => [at,all,verified,null]) },
    pace: numbers.pace && { bucket_seconds: numbers.pace.bucket_seconds, rows: numbers.pace.rows },
    ...(stars && { star: stars }) }
  // Only the refresh client needs the rows. Bind them to this page and send gaps
  // in quarter-hours instead of repeating the timestamp of each nonempty bucket.
  const checked = project(receipt, { now: Infinity })
  let rows = null
  if (checked) {
    rows = { history: checked.history.rows, pace: checked.pace.rows.map(([at, all, verified], i, list) =>
      [(at - (list[i - 1]?.[0] ?? 0)) / checked.pace.bucket_seconds, all, verified]) }
    delete receipt.history.rows
    delete receipt.pace.rows
  }
  const client = read('site/latest-numbers.mjs') + `\nboot(window,document,fetch,${JSON.stringify(rows)})\n`
  const integrity = rows ? ` integrity="sha256-${createHash('sha256').update(client).digest('base64')}"` : ''
  const marker = receipt ? `<div hidden data-latest-receipt>${safe(JSON.stringify(receipt))}</div>` : ''
  const html = readFileSync(join(OUT, name+'.html'), 'utf8')
  write(name+'.html', html.replace('</body>', () => `${marker}<script type="module" src="${named('latest-numbers.mjs', client)}"${integrity}></script></body>`))
}
page('README.md', '/', { title: 'Spool: Claude Code, Codex, Grok and local models as one team', about, nodes: data })
/* The same page with a script before all others that says on the screen what the browser does with it. */
const first = readFileSync(join(OUT, 'index.html'), 'utf8')
write('look.html', first.replace('<script src=', `<meta name="robots" content="noindex">\n  <script src="${named('look.js')}"></script>\n  <script src=`))
attachLatest('index')
write('404.html', fill(read('site/404.html'), files))

const link = (file, name, here) => `<a href="${pages.get(file)}"${file === here ? ' aria-current="page"' : ''}>${safe(name)}</a>`
const papers = named('docs.css')
const paper = (here, { body, parts }, more = `<a href="${REPO}/edit/main/${here}">Change this page</a>`) => {
  const sections = parts.length > 1 ? `<ul>${parts.map(([id, text]) => `<li><a href="#${id}">${safe(text)}</a></li>`).join('')}</ul>` : ''
  const item = ({ file, name }) => `<li>${link(file, name, here)}${file === here ? sections : ''}</li>`
  if (sections && here.startsWith('docs/')) body = body.replace('</h1>', () =>
    `</h1>\n<details class="sections"><summary>On this page</summary>${sections}</details>`)
  return `<link rel="stylesheet" href="${papers}">
<main id="content" class="doc">
<article>
${body}
<p class="small end">${more} <a href="${pages.get(here)}.md">Read it as Markdown</a></p>
</article>
<nav class="pages" aria-label="Documentation">
<ul>${item({ file: 'docs/README.md', name: 'All pages' })}${item({ file: 'site/agents.md', name: 'For agents' })}${item({ file: CHANGELOG, name: 'Changelog' })}</ul>
${list.map(({ subject, pages }) => `<p>${safe(subject)}</p><ul>${pages.map(item).join('')}</ul>`).join('\n')}
</nav>
</main>`
}
const crumbs = (...steps) => [{ '@type': 'BreadcrumbList', itemListElement: steps.map(([name, address], i) => ({ '@type': 'ListItem', position: i + 1, name, item: SITE + address })) }]

/* Contact, with its own small script and field styles, outside the home page's first load. */
const pricing = loadPricing(ROOT)
page('site/pricing.md', '/pricing', {
  title: 'Spool Cloud pricing', words: 'Spool Cloud pricing',
  about: 'Plans for Spool Cloud: Local, pay as you go, Pro, Team and Enterprise.',
  nodes: crumbs(['Spool', '/'], ['Spool Cloud pricing', '/pricing']),
  main: `<link rel="stylesheet" href="${named('pricing.css')}">\n${pricingHtml(pricing)}`,
})

const accountCss = named('account.css'), accountJs = named('account.js')
page('site/account.md', '/account', {
  title: 'Spool Cloud account', words: 'Account', article: false,
  about: 'Sign in with GitHub to use Spool Cloud, see your plan and linked factories.',
  nodes: crumbs(['Spool', '/'], ['Account', '/account']),
  main: `<link rel="stylesheet" href="${accountCss}">
${read('site/account.html')}
<script type="module" src="${accountJs}"></script>`,
})
page('site/account-device.md', '/account/device', {
  title: 'Allow the command line - Spool', words: 'Allow the command line', article: false,
  about: 'Approve a Spool command-line sign-in with the code it shows.',
  nodes: crumbs(['Spool', '/'], ['Account', '/account'], ['Allow the command line', '/account/device']),
  main: `<link rel="stylesheet" href="${accountCss}">
${read('site/account-device.html')}
<script type="module" src="${accountJs}"></script>`,
})
page('site/cloud-device.md', '/cloud/device', {
  title: 'Allow this computer - Spool', words: 'Allow this computer', article: false,
  about: 'Approve a Spool Cloud command-line sign-in with the code it shows.',
  nodes: crumbs(['Spool', '/'], ['Account', '/account'], ['Allow this computer', '/cloud/device']),
  main: `<link rel="stylesheet" href="${accountCss}">
${read('site/cloud-device.html')}
<script type="module" src="${accountJs}"></script>`,
})

page('site/contact.md', '/contact', {
  title: 'Contact the Spool team', words: 'Contact the Spool team', article: false,
  about: 'Get help with implementation, deployment, commercial licensing and enterprise support for Spool.',
  nodes: crumbs(['Spool', '/'], ['Contact the Spool team', '/contact']),
  main: `<link rel="stylesheet" href="${named('contact.css')}">
<main id="content">
${contactForm}<script type="module" src="${named('contact.js')}"></script>
</main>`,
})
page('site/connect.md', '/connect', {
  title: 'Connect a computer or a plan - Spool', words: 'Connect a computer or a plan',
  about: 'Connecting a computer, a local model or a subscription to Spool Cloud is not open yet.',
  nodes: crumbs(['Spool', '/'], ['Connect a computer or a plan', '/connect']),
  main: paper('site/connect.md', toHtml('site/connect.md')),
})

const texts = new Map(['site/agents.md', ...list.flatMap(({ pages }) => pages.map(({ file }) => file))].map(file => [file, toHtml(file)]))
for (const [file, text] of texts) {
  const address = pages.get(file), { title, about } = text
  page(file, address, {
    title: title.includes('Spool') ? title : `${title} - Spool`, about, main: paper(file, text), words: title,
    nodes: crumbs(['Spool', '/'], ...address === '/agents' ? [] : [['Documentation', '/docs']], [title, address]),
  })
}
/* What is proven has a page of its own kind. */
const markOf = id => table.filter(one => one.id === id && one.mark).map(({ mark }) => logo(mark))[0] ?? '<i></i>'
const told = toHtml(NUMBERS)
told.body = decorateRunHtml(told.body, publicRuns)
page(NUMBERS, '/numbers', {
  words: told.title, title: `${told.title} in Spool`, about: told.about, nodes: crumbs(['Spool', '/'], [told.title, '/numbers']),
  main: `<link rel="stylesheet" href="${papers}">\n<main id="content" class="doc numbers">\n${numbers ? draw(numbers, told.body, markOf) : told.body}\n<script type="module" src="${named('pace.mjs')}"></script>\n</main>`,
})
attachLatest('numbers')
/* The list of pages gets a line about each. */
const front = toHtml('docs/README.md')
page('docs/README.md', '/docs', {
  words: 'Documentation', title: 'Documentation - Spool', about: 'How to set up Spool, connect coding agents and models, give out jobs, watch them, keep keys safe and build on it.',
  main: paper('docs/README.md', { parts: [], body: front.body.replace(/<div class="scroll">[^]*?<\/table><\/div>/, () => list.map(({ subject, pages }) =>
    `<h2>${safe(subject)}</h2>\n<dl>${pages.map(({ file, name }) => `<dt>${link(file, name)}</dt><dd>${safe(texts.get(file).about)}</dd>`).join('')}</dl>`).join('\n')) }),
  nodes: crumbs(['Spool', '/'], ['Documentation', '/docs']),
})

/* Every version has an address of its own, on the page and in the feed. */
const news = toHtml(CHANGELOG), entries = []
news.body = news.body.replace(/<h3 id.*?><a.*?>(.*?)<\/a>/g, '<h3>$1')
  .replace(/<h2 id.*?><a.*?>(v[\d.]+) \((.*?)\)<\/a><\/h2>([^]*?)(?=<h2|$)/g, (_, version, date, text) => {
    const time = `${date}T00:00:00Z`, address = `${SITE}/changelog#${version}`
    entries.push(`<entry><id>${FEED_ID}#${version}</id><title>Spool ${version}</title><updated>${time}</updated><link href="${address}"/><content type="html">${safe(text.replace(/href="\//g, `href="${SITE}/`))}</content></entry>`)
    return `<h2 id="${version}"><a href="#${version}">${version}</a> <time datetime="${date}">${long(date)}</time></h2>${text}`
  })
news.parts = [...news.body.matchAll(/<h2 id="(.*?)"/g)].map(([, version]) => [version, version])
page(CHANGELOG, '/changelog', {
  words: `New in Spool ${release.version}`, title: 'Changelog - Spool', about: news.about, main: paper(CHANGELOG, news, '<a href="/changelog.atom">Follow it as a feed</a>'),
  nodes: crumbs(['Spool', '/'], ['Changelog', '/changelog']),
})
write('changelog.atom', `<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
<id>${FEED_ID}</id><title>What is new in Spool</title>${entries[0].match(/<updated>.*?<\/updated>/)[0]}
<link href="${SITE}/changelog"/><link rel="self" href="${SITE}/changelog.atom"/><author><name>Ashlr</name></author>
${entries.join('\n')}
</feed>
`)

/* What the pages show, and the rest of the folder as it is. */
const pictures = new Set([...pages.keys()].filter(file => file.endsWith('.md')).flatMap(file =>
  [...source(file).matchAll(/(?:src|srcset)="([^"]+)"/g)].map(([, to]) => place(to, file))).filter(to => to.startsWith('/docs/')))
for (const name of pictures) cpSync(join(ROOT, name), join(OUT, name))
for (const name of readdirSync(join(ROOT, 'site'))) {
  if (kept(name)) cpSync(join(ROOT, 'site', name), join(OUT, name), { recursive: true })
}

// A browser that can fetches the next page while somebody is about to open it. vercel.json names this file.
write('ahead.json', JSON.stringify({ prefetch: [{ where: { href_matches: ['/docs', '/docs/*', '/numbers'] }, eagerness: 'moderate' }] }))

/* For agents: a list of the pages, all of them in one file, and the skill where `npx skills add` looks. */
const everything = [...pages.keys()].filter(file => file.endsWith('.md') && file !== CHANGELOG)
const full = everything.map(file => `<!-- ${SITE}${pages.get(file)} -->\n\n${toMarkdown(file).replace(/^>.*\n\n/, '')}`).join('\n\n')
write('llms-full.txt', full)
write('llms.txt', fill(read('site/llms.txt'), {
  size: `${Math.round(Buffer.byteLength(full) / 1000)} KB`,
  'works with': works.map(([name, about, rows]) => `### ${name}\n\n${about}\n\n${rows.map(({ name, how, status, page }) => `- ${name}: ${status ? status + '. ' : ''}${how} [Guide](${away(page, '')})`).join('\n')}`).join('\n\n'),
  pages: [...list.flatMap(({ pages }) => pages.map(({ file, name }) => `- [${name}](${away(file, '')}): ${texts.get(file).about}`)), `- [Spool Cloud pricing](${SITE}/pricing.md): plans, included usage, and that bring-your-own compute is not billed.`, `- [Account](${SITE}/account.md): sign in with GitHub for Spool Cloud.`, `- [Allow the command line](${SITE}/account/device.md): approve a command-line sign-in.`, `- [Allow this computer](${SITE}/cloud/device.md): approve a Spool Cloud command-line sign-in.`, `- [Contact the Spool team](${SITE}/contact.md): implementation, deployment, licensing and enterprise support.`, `- [Connect a computer or a plan](${SITE}/connect.md): not open yet. Your account shows what is linked.`].join('\n'),
}))
write('404.md', `# There is no page at this address\n\nEvery page of Spool: ${SITE}/llms.txt\nThe documentation: ${SITE}/docs.md\n`)
const skill = read(SKILL)
write(skillAt, skill)
write('.well-known/agent-skills/index.json', JSON.stringify({
  $schema: 'https://schemas.agentskills.io/discovery/0.2.0/schema.json',
  skills: [{
    name: 'spool', type: 'skill-md', description: skill.match(/^description: (.*)$/m)[1], url: skillAt,
    digest: `sha256:${createHash('sha256').update(skill).digest('hex')}`,
  }],
}, null, 2))
write('sitemap.xml', `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${map.map(({ address, day }) => `<url><loc>${SITE}${address}</loc>${day ? `<lastmod>${day}</lastmod>` : ''}</url>`).join('\n')}
</urlset>
`)
console.log(`${map.length} pages and Spool ${release.version} in ${OUT}`)
