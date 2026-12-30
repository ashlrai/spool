// What an agent needs to know about one element of a local page: how to find it, what it
// is, how it looks and which files may make it. What a person typed or stored stays out.
//
//   node desktop/scripts/page-element.mjs URL --selector SELECTOR --note TEXT [--search ROOT]
//   node desktop/scripts/page-element.mjs URL --pick --note TEXT [--search ROOT]
import { closeSync, fstatSync, openSync, readFileSync, readdirSync, realpathSync } from 'node:fs'
import { extname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'
import { chromium } from '@playwright/test'

const MOST = { selector: 500, name: 200, text: 200, html: 2000, note: 2000, files: 20, read: 5000, file: 512 * 1024 }
const STYLES = ['display', 'position', 'flex-direction', 'justify-content', 'align-items', 'grid-template-columns', 'z-index',
  'box-sizing', 'width', 'height', 'margin', 'padding', 'gap', 'border', 'border-radius', 'color', 'background-color',
  'font-family', 'font-size', 'font-weight', 'line-height', 'text-align']
const SOURCES = new Set(['.astro', '.css', '.erb', '.htm', '.html', '.js', '.jsx', '.less', '.mjs', '.php', '.py', '.rb', '.scss', '.svelte', '.ts', '.tsx', '.vue'])
const SKIP = new Set(['node_modules', 'target', 'dist', 'build', 'out', 'vendor', 'coverage', 'test-results'])
const LOOPBACK = /^(localhost|\[::1\]|127(\.\d{1,3}){3})$/

export function local(address) {
  let url
  try { url = new URL(address) } catch { return false }
  return ['http:', 'https:'].includes(url.protocol) && LOOPBACK.test(url.hostname) && !url.username && !url.password
}

/** A browser of its own, with nothing saved, that reaches this computer and nothing else. */
async function open(headless) {
  const browser = await chromium.launch({
    headless,
    executablePath: process.env.SPOOL_TEST_CHROME || undefined,
    // Whatever is not on this computer goes to a proxy that is not there. This holds for
    // redirects and sockets too, which a route does not see.
    proxy: { server: 'http://127.0.0.1:9', bypass: 'localhost,127.0.0.1,[::1]' },
  })
  const context = await browser.newContext({ serviceWorkers: 'block', reducedMotion: 'reduce' })
  await context.route(url => !local(url.href), route => route.abort())
  return { browser, page: await context.newPage() }
}

/** Waits for the person to click one element, and marks it. The click does nothing else. */
export async function pick(page, timeout = 5 * 60_000) {
  await page.evaluate(() => {
    let shown
    const over = event => {
      if (shown) shown.element.style.outline = shown.before
      const element = event.target
      shown = { element, before: element.style.outline }
      element.style.outline = '2px solid #e5484d'
    }
    const click = event => {
      event.preventDefault()
      event.stopImmediatePropagation()
      if (event.type !== 'click') return
      if (shown) shown.element.style.outline = shown.before
      document.removeEventListener('mouseover', over, true)
      event.target.setAttribute('data-spool-picked', '')
    }
    document.addEventListener('mouseover', over, true)
    for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) document.addEventListener(type, click, true)
    document.documentElement.setAttribute('data-spool-picking', '')
  })
  await page.waitForSelector('[data-spool-picked]', { state: 'attached', timeout })
  return page.locator('[data-spool-picked]')
}

/** Runs in the page. It reads the looks first, then empties every field, then reads the rest. */
function read(element, { styles, most }) {
  if (element.getRootNode() !== document) throw new Error('the element is inside a shadow tree')
  if (element.closest('script,style,template,noscript')) throw new Error('scripts and styles are not read')
  const computed = getComputedStyle(element)
  const looks = Object.fromEntries(styles.map(name => [name, computed.getPropertyValue(name).slice(0, most.text)]))
  const box = element.getBoundingClientRect()
  const unique = selector => document.querySelectorAll(selector).length === 1
  const steps = []
  for (let at = element; at; at = at.parentElement) {
    if (at.id && unique('#' + CSS.escape(at.id))) { steps.unshift('#' + CSS.escape(at.id)); break }
    const same = [...(at.parentElement?.children ?? [])].filter(other => other.localName === at.localName)
    steps.unshift(CSS.escape(at.localName) + (same.length > 1 ? `:nth-of-type(${same.indexOf(at) + 1})` : ''))
    if (unique(steps.join(' > '))) break
  }
  for (const field of document.querySelectorAll('input,textarea,select,[contenteditable]:not([contenteditable="false"])')) {
    if (field instanceof HTMLInputElement) {
      if (['button', 'submit', 'reset'].includes(field.type)) continue
      if (field.type !== 'file') field.value = ''
      field.removeAttribute('value')
    } else if (field instanceof HTMLSelectElement) field.selectedIndex = -1
    else field.textContent = ''
  }
  for (const hidden of document.querySelectorAll('script,style,template,noscript')) hidden.textContent = ''
  // Only attributes that say what an element is. Others can hold anything.
  const kept = ['id', 'class', 'type', 'name', 'role', 'for', 'alt', 'title', 'placeholder', 'aria-label', 'aria-labelledby', 'href', 'src']
  const copy = node => {
    if (node.nodeType === Node.TEXT_NODE) return document.createTextNode(node.textContent)
    if (node.nodeType !== Node.ELEMENT_NODE || node.matches('script,style,template,noscript')) return null
    const twin = document.createElementNS(node.namespaceURI, node.localName)
    for (const name of kept) {
      let value = node.getAttribute(name)
      if (value === null) continue
      // A query or a data address can carry a key.
      if (name === 'href' || name === 'src') value = /^(data|javascript|blob):/i.test(value.trim()) ? '' : value.split(/[?#]/)[0].replace(/\/\/[^/]*@/, '//')
      twin.setAttribute(name, value)
    }
    for (const child of node.childNodes) {
      const next = copy(child)
      if (next) twin.append(next)
    }
    return twin
  }
  const twin = copy(element)
  const own = [...twin.childNodes].filter(node => node.nodeType === Node.TEXT_NODE).map(node => node.textContent).join(' ')
  return {
    selector: steps.join(' > '), tag: element.localName, id: element.id, classes: [...element.classList],
    html: twin.outerHTML, text: own.replace(/\s+/g, ' ').trim(),
    size: { width: Math.round(box.width), height: Math.round(box.height) }, styles: looks,
  }
}

/** The files of a project in which the id, a class or the text appears. Hints, not proof. */
export function search(root, element) {
  const word = value => new RegExp(`(?<![\\w-])${value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?![\\w-])`)
  const terms = []
  if (element.id.length > 1) terms.push([`id ${element.id}`, word(element.id), 4])
  for (const name of element.classes.filter(name => name.length > 1).slice(0, 10)) terms.push([`class ${name}`, word(name), 2])
  if (element.text.length >= 4 && element.text.length <= 80) terms.push(['text', { test: source => source.includes(element.text) }, 3])
  const base = realpathSync(root), found = []
  let seen = 0, cut = false
  const walk = dir => {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (entry.name.startsWith('.') || SKIP.has(entry.name)) continue
      const path = join(dir, entry.name)
      // A link could lead out of the project, so none is followed.
      if (entry.isDirectory()) walk(path)
      else if (entry.isFile() && SOURCES.has(extname(entry.name))) {
        if (seen++ >= MOST.read) { cut = true; return }
        const file = openSync(path, 'r')
        let source
        try {
          if (fstatSync(file).size > MOST.file) { cut = true; continue }
          source = readFileSync(file, 'utf8')
        } finally { closeSync(file) }
        const hits = terms.filter(([, pattern]) => pattern.test(source))
        if (hits.length) found.push({ file: relative(base, path).split(sep).join('/'), matches: hits.map(([what]) => what), weight: hits.reduce((sum, hit) => sum + hit[2], 0) })
      }
    }
  }
  walk(base)
  found.sort((a, b) => b.weight - a.weight || a.file.localeCompare(b.file))
  return { files: found.slice(0, MOST.files).map(({ file, matches }) => ({ file, matches })), cut: cut || found.length > MOST.files }
}

/** At most so many bytes, without half a letter at the end. */
function clip(text, bytes) {
  const all = Buffer.from(text)
  if (all.length <= bytes) return text
  return all.subarray(0, bytes).toString('utf8').replace(/\uFFFD+$/, '')
}

export async function inspect(address, { selector, note, root, picking = false }) {
  if (!local(address)) throw new Error('only pages on this computer are opened, such as http://127.0.0.1:3000/')
  const { browser, page } = await open(!picking)
  try {
    await page.goto(address, { timeout: 30_000 })
    if (!local(page.url())) throw new Error('the page led away from this computer')
    const found = picking ? await pick(page) : page.locator(`css=${selector}`)
    if (!picking) {
      await found.first().waitFor({ state: 'attached', timeout: 5000 }).catch(() => { throw new Error('no element has this selector') })
      const count = await found.count()
      if (count > 1) throw new Error(`${count} elements have this selector, name one`)
    }
    const { id, classes, ...element } = await found.evaluate(read, { styles: STYLES, most: MOST })
    // Read after the fields were emptied. Only the first line, and nothing after its colon.
    const first = (await found.ariaSnapshot({ timeout: 5000 }).catch(() => '')).split('\n')[0]
    const [, role = 'generic', quoted] = /^- ([a-z]+)(?: ("(?:[^"\\]|\\.)*"))?/.exec(first) ?? []
    let name = ''
    try { name = quoted ? JSON.parse(quoted) : '' } catch { name = quoted.slice(1, -1) }
    const hints = root ? search(root, { id, classes, text: element.text }) : null
    const cut = []
    const bounded = (key, value, most) => {
      if (value.length <= most) return value
      cut.push(key)
      return value.slice(0, most)
    }
    const at = new URL(page.url())
    const result = {
      // Without the query, which can carry a key.
      page: at.origin + at.pathname,
      selector: bounded('selector', element.selector, MOST.selector),
      tag: element.tag,
      role,
      name: bounded('name', name, MOST.name),
      html: bounded('html', element.html, MOST.html),
      size: element.size,
      styles: element.styles,
    }
    if (hints) {
      result.files = hints.files
      if (hints.cut) cut.push('files')
    }
    const looks = ['display', 'width', 'height', 'margin', 'padding', 'color', 'background-color', 'font-size', 'font-weight']
    const text = [
      `Page: ${result.page}`,
      `Element: ${result.selector} (${role}${result.name ? ` "${result.name}"` : ''})`,
      `Change: ${note}`,
      `Now: ${looks.map(key => `${key} ${result.styles[key]}`).join('; ')}`,
      ...(hints?.files.length ? [`Perhaps in: ${hints.files.slice(0, 5).map(hit => hit.file).join(', ')}`] : []),
    ].join('\n')
    result.note = clip(text, MOST.note)
    if (result.note !== text) cut.push('note')
    result.cut = cut
    return result
  } finally {
    await browser.close()
  }
}

async function main() {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: { selector: { type: 'string' }, note: { type: 'string' }, search: { type: 'string' }, pick: { type: 'boolean' } },
  })
  if (positionals.length !== 1 || values.note === undefined || !values.selector === !values.pick) {
    throw new Error('use: page-element.mjs URL (--selector SELECTOR | --pick) --note TEXT [--search ROOT]')
  }
  const result = await inspect(positionals[0], { selector: values.selector, note: values.note, root: values.search, picking: values.pick })
  process.stdout.write(JSON.stringify(result, null, 2) + '\n')
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch(error => {
    process.stderr.write(`page-element: ${String(error.message).split('\n')[0]}\n`)
    process.exitCode = 2
  })
}
