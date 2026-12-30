// What a change did to a page, for whoever reviews it. From the main folder:
// node desktop/scripts/page-compare.mjs --before URL --after URL --out DIR
import { chromium, webkit } from '@playwright/test'
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { createServer, request } from 'node:http'
import { connect } from 'node:net'
import { join } from 'node:path'
import { pipeline } from 'node:stream'
import { parseArgs } from 'node:util'

const USE = 'Name two pages and a new folder: --before URL --after URL --out DIR'
const VIEWS = [390, 1440].flatMap(width => ['light', 'dark'].map(colors => ({ width, colors })))
/** For a page to load, or for one picture of it. */
const LONGEST = 30_000
/** So many elements of a page can be compared, and so long is a name in the report. */
const MOST = 4000, LONG = 200

const local = url => /^(localhost|127(\.\d+){3}|\[::1\])$/.test(url.hostname)

function address(text) {
  const url = URL.canParse(text) && new URL(text)
  if (url && (url.username || url.password)) throw new Error('Leave the name and the password out of the address.')
  if (!url || !/^https?:$/.test(url.protocol) || !local(url)) {
    throw new Error(`${text} is not a page of this computer, such as http://127.0.0.1:4173/`)
  }
  return url.href
}

/** What was answered with an error. Chrome does not tell the number if no text came with it. */
const refused = new Map()

/**
 * All that a page asks for goes through here, also what a redirect or a socket
 * leads to, and nothing else than this computer is asked.
 */
const guard = createServer((asked, answer) => {
  const url = URL.canParse(asked.url) && new URL(asked.url)
  if (!url || !local(url)) return answer.writeHead(403).end()
  const on = request(url, { method: asked.method, headers: asked.headers }, came => {
    if (came.statusCode >= 400) refused.set(url.href, came.statusCode)
    answer.writeHead(came.statusCode, came.rawHeaders)
    pipeline(came, answer, () => {})
  })
  on.on('error', () => answer.destroy())
  answer.on('close', () => on.destroy())
  asked.pipe(on)
}).on('connect', (asked, near, first) => {
  const url = URL.canParse('http://' + asked.url) && new URL('http://' + asked.url)
  if (!url || !local(url)) return near.end('HTTP/1.1 403 Forbidden\r\n\r\n')
  const far = connect(Number(url.port || 80), url.hostname.replace(/[[\]]/g, ''), () => {
    near.write('HTTP/1.1 200 OK\r\n\r\n')
    far.write(first)
    far.pipe(near).pipe(far)
  })
  for (const [one, other] of [[near, far], [far, near]]) {
    one.on('error', () => other.destroy()).on('close', () => other.destroy())
  }
})

/** Every element that a screen reader tells of, in the order of the page. */
const elements = nodes => nodes.flatMap(node => typeof node === 'string' || node.role === 'text' ? [] :
  [{ role: node.role, name: node.name ?? '' }, ...elements(node.children ?? [])])

/**
 * What only one of both pages has. If another one of the same kind is in its
 * place between the same neighbors, it changed its name.
 */
function changes(before, after) {
  const same = (i, j) => before[i].role === after[j].role && before[i].name === after[j].name
  // How many both have in common from here on, to keep as many as possible.
  const common = Array.from({ length: before.length + 1 }, () => new Uint16Array(after.length + 1))
  for (let i = before.length - 1; i >= 0; i--) {
    for (let j = after.length - 1; j >= 0; j--) {
      common[i][j] = same(i, j) ? common[i + 1][j + 1] + 1 : Math.max(common[i + 1][j], common[i][j + 1])
    }
  }
  const told = { appeared: [], disappeared: [], renamed: [] }
  let gone = [], come = []
  const settle = () => {
    for (const { role, name } of gone) {
      const now = come.findIndex(one => one.role === role)
      if (now < 0) told.disappeared.push({ role, name: name.slice(0, LONG) })
      else told.renamed.push({ role, before: name.slice(0, LONG), after: come.splice(now, 1)[0].name.slice(0, LONG) })
    }
    told.appeared.push(...come.map(({ role, name }) => ({ role, name: name.slice(0, LONG) })))
    gone = []
    come = []
  }
  let i = 0, j = 0
  while (i < before.length || j < after.length) {
    if (i < before.length && j < after.length && same(i, j)) {
      settle()
      i++
      j++
    } else if (j === after.length || i < before.length && common[i + 1][j] >= common[i][j + 1]) gone.push(before[i++])
    else come.push(after[j++])
  }
  settle()
  return told
}

/** One page in a browser that knows nothing yet. */
async function look(browser, page, { width, colors }, at, blocked) {
  const context = await browser.newContext({
    viewport: { width, height: 900 }, colorScheme: colors, reducedMotion: 'reduce',
    serviceWorkers: 'block', acceptDownloads: false,
  })
  try {
    context.setDefaultTimeout(LONGEST)
    context.on('request', asked => {
      const url = new URL(asked.url())
      if (/^https?:$/.test(url.protocol) && !local(url)) blocked.add(url.hostname)
    })
    // Both pages tell the same time, or a clock would be a difference.
    await context.clock.setFixedTime(at)
    const tab = await context.newPage()
    let answer
    tab.on('response', came => {
      const asked = came.request()
      if (asked.isNavigationRequest() && asked.frame() === tab.mainFrame()) answer = came
    })
    const fails = why => new Error(`${page} did not load: ${why}`)
    await tab.goto(page).catch(error => {
      const status = refused.get(page)
      throw fails(status ? `the answer was ${status}` : String(error.message).split('\n')[0])
    })
    // What still moves would be a difference too.
    const shoot = () => tab.screenshot({ fullPage: true, animations: 'disabled', scale: 'css' })
    let picture = await shoot(), steady = false
    for (let tries = 0; tries < 10 && !steady; tries++) {
      await tab.waitForTimeout(100)
      const next = await shoot()
      steady = next.equals(picture)
      picture = next
    }
    const found = elements(await tab.ariaSnapshotJSON())
    // A script can lead somewhere else after the first answer.
    const url = new URL(tab.url())
    if (!local(url)) throw fails(`it leads to ${url.host || url.href}`)
    if (!answer?.ok()) throw fails(`the answer was ${answer?.status() ?? 'none'}`)
    if (found.length > MOST) throw new Error(`${page} has more than ${MOST} elements to compare`)
    return { picture, steady, elements: found }
  } finally {
    await context.close()
  }
}

async function main() {
  const option = { type: 'string' }
  const { values } = parseArgs({ options: { before: option, after: option, out: option } })
  if (!values.before || !values.after || !values.out) throw new Error(USE)
  const [before, after, out] = [address(values.before), address(values.after), values.out]
  if (existsSync(out)) throw new Error(`${out} is there already. Name a new folder.`)
  await new Promise((ready, failed) => guard.once('error', failed).listen(0, '127.0.0.1', ready))
  // As in the tests of the app: Safari's engine on a Mac and Chrome's elsewhere.
  const executablePath = process.env.SPOOL_TEST_CHROME || undefined
  const engine = !executablePath && process.platform === 'darwin' ? webkit : chromium
  const browser = await engine.launch({ executablePath, proxy: { server: `http://127.0.0.1:${guard.address().port}` } })
  const views = [], pictures = [], blocked = new Set(), at = new Date()
  try {
    for (const view of VIEWS) {
      const shown = await Promise.all([before, after].map(page => look(browser, page, view, at, blocked)))
      const files = ['before', 'after'].map(side => `${side}-${view.width}-${view.colors}.png`)
      files.forEach((file, n) => pictures.push([file, shown[n].picture]))
      views.push({
        ...view, before: files[0], after: files[1],
        differs: !shown[0].picture.equals(shown[1].picture), steady: shown.every(one => one.steady),
        ...changes(shown[0].elements, shown[1].elements),
      })
    }
  } finally {
    await browser.close()
  }
  // Only now, so a page that fails leaves no folder.
  mkdirSync(out)
  for (const [file, picture] of pictures) writeFileSync(join(out, file), picture)
  const report = { version: 1, before, after, views, blocked: [...blocked].sort() }
  writeFileSync(join(out, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  const differ = views.filter(view => view.differs).length
  console.log(`${differ} of ${views.length} views differ. See ${join(out, 'report.json')}`)
}

await main().catch(error => {
  console.error(error.message)
  process.exitCode = 2
})
guard.close()
guard.closeAllConnections()
