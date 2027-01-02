// The phone's view of one factory. Everything shown comes from the engine and
// is placed as text, never as HTML.
import { parse, plain, webLink } from './markdown.mjs'

const app = document.getElementById('app')

// The page's policy refuses a style that is set as an attribute.
const set = (node, name, value) => name === 'style' ? node.style.cssText = value : node.setAttribute(name, value)
function fill(node, props, kids) {
  for (const [name, value] of Object.entries(props)) {
    if (value == null || value === false) continue
    if (name === 'key' || name.startsWith('on')) node[name] = value
    else set(node, name, value)
  }
  node.append(...kids.flat(3).filter(Boolean))
  return node
}
// As in `h('p.soft', { id }, 'Text')`.
const make = space => (name, ...kids) => {
  const [tag, ...kinds] = name.split('.'), props = kids[0]?.constructor === Object && kids.shift()
  return fill(document.createElementNS(space, tag), { ...props, class: [...kinds, props?.class].filter(Boolean).join(' ') || null }, kids)
}
const h = make('http://www.w3.org/1999/xhtml'), s = make('http://www.w3.org/2000/svg')

// Only what differs is touched. The rest keeps its focus and its scroll position.
function merge(old, next) {
  if (old.nodeType === 3) return old.data === next.data || (old.data = next.data)
  for (const { name } of [...old.attributes]) if (name !== 'aria-disabled' && !next.hasAttribute(name)) old.removeAttribute(name)
  for (const { name, value } of next.attributes) if (old.getAttribute(name) !== value) set(old, name, value)
  old.onclick = next.onclick
  const rest = [...old.childNodes], kids = [...next.childNodes].map(kid => {
    const at = rest.findIndex(n => n.nodeName === kid.nodeName && n.key === kid.key)
    if (at < 0) return kid
    const [twin] = rest.splice(at, 1)
    merge(twin, kid)
    return twin
  })
  rest.forEach(n => n.remove())
  kids.forEach((kid, n) => { if (old.childNodes[n] !== kid) old.insertBefore(kid, old.childNodes[n]) })
}
// A keyboard reads where the focus is, a finger in the middle of the screen. In
// Safari a tap gives `:focus-visible` too.
let keys
onkeydown = onpointerdown = e => { keys = !!e.key }
// An iPhone does not scroll to a focused button.
addEventListener('focusin', e => keys && e.target.scrollIntoView({ block: 'nearest' }))
const top = e => e?.getBoundingClientRect().top
function put(node, ...kids) {
  const held = document.activeElement
  const seen = keys && held.closest('main *') || [...view.querySelectorAll('*')].findLast(e => top(e) < innerHeight / 2), was = top(seen)
  merge(node, fill(node.cloneNode(), {}, kids))
  // What is being read stays in its place. With the keyboard of an iPhone open,
  // this would move the text box.
  const moved = top(seen) - was
  if (moved && scrollY > 0 && seen.isConnected && !held.matches('textarea')) scrollBy(0, moved)
  if (held !== document.activeElement) refocus(held)
}
// What had the focus can stand in another group since, or be gone.
function refocus(old) {
  const next = old.isConnected ? old : [...view.querySelectorAll('button')].find(b => b.key && b.key === old.key)
  ;(next ?? document.querySelector('dialog .round') ?? view).focus({ preventScroll: true })
}

const paths = {
  inbox: 'M22 12h-6l-2 3h-4l-2-3H2M5.5 5L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.5-7a2 2 0 0 0-1.8-1H7.3a2 2 0 0 0-1.8 1z',
  now: 'M3 11l9-8 9 8v10h-6v-7H9v7H3z',
  jobs: 'M3 6l1.5 1.5L7 5M3 13l1.5 1.5L7 12M11 6h10M11 13h10M11 20h10M4 20h1',
  usage: 'M12 14l4-4M3.3 19a10 10 0 1 1 17.4 0',
  leader: 'M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z',
  close: 'M18 6L6 18M6 6l12 12',
  send: 'M12 19V5M5 12l7-7 7 7',
  play: 'M7 4l13 8-13 8z',
  pause: 'M8 5v14M16 5v14',
  stop: 'M6 6h12v12H6z',
  check: 'M20 6L9 17l-5-5',
  move: 'M5 12h14M13 6l6 6-6 6',
  note: 'M21 12a8 8 0 0 1-11.5 7.2L4 21l1.8-5.5A8 8 0 1 1 21 12z',
  cup: 'M4 9h13v6a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5zM17 11h1.5a2.5 2.5 0 0 1 0 5H17M8 3v2.5M12.5 3v2.5',
  laptop: 'M6 5h12a1 1 0 0 1 1 1v10H5V6a1 1 0 0 1 1-1zM2.5 19.5h19',
  chip: 'M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM9.5 9.5h5v5h-5zM9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3',
}
const icon = (name, size = 20) => s('svg.icon', { viewBox: '0 0 24 24', width: size, height: size, 'aria-hidden': 'true' }, s('path', { d: paths[name] }))

const names = {
  codex: 'Codex', claude: 'Claude', opus: 'Claude Opus', sonnet: 'Claude Sonnet', haiku: 'Claude Haiku', fable: 'Claude Fable',
  agy: 'Antigravity', gemini: 'Gemini', grok: 'Grok', glm: 'GLM', openai: 'OpenAI', anthropic: 'Anthropic', xai: 'xAI', devin: 'Devin',
  cursor: 'Cursor', qwen: 'Qwen', local: 'Local model', ollama: 'Ollama', search: 'Search worker',
}
const windows = { short: 'short window', week: 'weekly', day: 'daily', grant: 'credits' }
const pretty = id => id.replace(/[_-]/g, ' ').replace(/^./, c => c.toUpperCase())
function workerName(id) {
  const words = id.split('-'), of = (kind, own) => own.join('') && names[kind] && names[kind] + ', ' + pretty(own.join('-'))
  return names[id] ?? (of(words[0], words.slice(1)) || of(words.at(-1), words.slice(0, -1)) || pretty(id))
}
const jobName = id => id.startsWith('find-') ? 'Repair ' + id.slice(5, 13) : id.replace(/([a-f0-9]{8})[a-f0-9]{25,}/g, '$1…')
const brands = { opus: 'claude', fable: 'claude', duet: 'claude', agy: 'antigravity', google: 'gemini', glm: 'zai' }
function brand(id) {
  const base = id.split('-')[0], name = id.includes('qwen') ? 'qwen' : brands[base] ?? base
  return ['qwen', 'ollama', ...makers.flat()].find(n => n === name)
}
const logo = (name, size) => name ? h('img.mark.' + name, { src: '/brands/' + name + '.svg', width: size, height: size, alt: '' }) : icon('chip', size)
const mark = (id, size) => logo(brand(id), size)
function meter(id) {
  const [first, ...rest] = id.split('-'), last = rest.pop()
  const owner = { duet: 'Claude Duet', local: 'Local models' }[first] ?? names[first] ?? pretty(first)
  return { name: owner + (rest.length ? ' ' + pretty(rest.join(' ')) : ''), window: last && (windows[last] ?? pretty(last).toLowerCase()) }
}

function duration(n) {
  const [sec, min, hour, day] = [n % 60, n / 60 % 60, n / 3600 % 24, n / 86400].map(x => Math.max(0, Math.floor(x)))
  return day ? day + 'd ' + hour + 'h' : hour ? hour + 'h ' + min + 'm' : min ? min + 'm' : sec + 's'
}
// It never counts seconds, which would change a line with every look.
const ago = at => now() - at < 60 ? 'just now' : duration(now() - at) + ' ago'
function since(at) {
  const n = Math.max(0, Math.floor(now() - at))
  return Math.floor(n / 60) + ':' + String(n % 60).padStart(2, '0')
}
const count = (n, what) => n + ' ' + what + (n === 1 ? '' : 's')
const time = at => new Date(at * 1000).toLocaleTimeString([], { timeStyle: 'short' })
/** The time, and the day if it is another one than today. */
const moment = at => new Date(at * 1000).toDateString() === new Date(now() * 1000).toDateString() ? time(at) :
  new Date(at * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })

let device = localStorage.getItem('spool.device')
// Another factory can answer at the same address later. Each has its own key.
const passes = () => JSON.parse(localStorage.getItem('spool.keys') ?? '{}')
const mine = () => Object.entries(passes()).find(([, key]) => key === device)?.[0]
function keep(factory) {
  if (device && passes()[factory] !== device) localStorage.setItem('spool.keys', JSON.stringify({ ...passes(), [factory]: device }))
}
let data = null, tab = 'now', problem = '', skew = 0
// After so many seconds without an answer, what is shown is old and time stands still.
const LATE = 15
const late = () => Date.now() / 1000 + skew - data.as_of
const now = () => data.as_of + Math.min(LATE, late())

class Refused extends Error {}
const trouble = err => err instanceof Refused ? err.message : 'Can’t reach your computer'
async function api(path, body) {
  const key = device
  const response = await fetch('/api/' + path, {
    method: body && 'POST', cache: 'no-store',
    // A dead line hangs for minutes. Only the leader may take so long.
    signal: body?.message ? null : AbortSignal.timeout?.(LATE * 1000),
    headers: { ...(key && { authorization: 'Bearer ' + key }), ...(body && { 'content-type': 'application/json' }) },
    body: body && JSON.stringify(body),
  })
  // A reply that breaks off counts as none.
  const result = await response.json()
  // Two can be on their way at once. After the first refusal the phone may have another key.
  if (response.status === 401 && key && key === device) shut(result.factory)
  if (!response.ok) throw new Refused(result.error)
  return result
}

/** The key does not open what answers there. */
function shut(there) {
  const own = mine(), all = passes(), other = there && own && there !== own, was = data?.name
  device = data = talk = null
  problem = sending = ''
  document.querySelector('dialog')?.remove()
  if (other && all[there]) {
    // This phone is paired with that one as well.
    use(all[there])
    return start()
  }
  if (!other) {
    delete all[own]
    localStorage.clear()
    if (Object.keys(all).length) localStorage.setItem('spool.keys', JSON.stringify(all))
    globalThis.caches?.delete('spool')
  }
  pairing('', other ? 'Another factory answers here now. This phone keeps its key to ' + (was ?? 'the first one') + ', so you can open this page again once that one is back.' : 'This phone is no longer paired.')
}
function use(key) {
  localStorage.setItem('spool.device', device = key)
  // What is told here belongs to the new key from now on.
  if (localStorage.getItem('spool.told')) localStorage.setItem('spool.told', 'again')
}

// A screen reader says what is added to a log, but all of a `status` again.
function tell(text, kind) {
  const line = h('p', { class: kind }, text)
  ;[...document.querySelectorAll(':is(body,[open])>.toasts')].at(-1).append(line)
  setTimeout(() => line.remove(), 4200)
}
/** Run an action once, whatever the tapping, and report how it went. */
async function act({ currentTarget: button }, path, body, done, after, kind) {
  if (button.ariaDisabled) return
  button.ariaDisabled = 'true'
  try { await api(path, body) } catch (err) { return tell(trouble(err), 'bad') } finally { button.ariaDisabled = null }
  after?.()
  tell(done, kind)
  poll()
}

function pairing(code = '', message = '') {
  const input = h('input', { id: 'code', value: code, autocomplete: 'one-time-code', autocapitalize: 'characters', autocorrect: 'off', spellcheck: 'false', maxlength: 11, placeholder: 'XXXX-XXXX', required: '' })
  const name = h('input', { id: 'name', value: /iPhone|iPad|Android/.exec(navigator.userAgent)?.[0] ?? 'Phone', maxlength: 40, required: '' })
  const error = h('p.error.bad', { role: 'alert' }, message)
  const button = h('button.primary.wide', 'Pair this phone')
  // A reply can get lost. With this the computer knows that the same phone asks again.
  const attempt = [...crypto.getRandomValues(new Uint8Array(16))].map(n => n.toString(16).padStart(2, '0')).join('')
  app.replaceChildren(h('main.pair',
    h('img', { src: '/spool.svg', width: 64, height: 64, alt: '' }),
    h('h1', 'Pair with Spool'),
    h('p', 'On your computer, open Phone access in Spool or run ', h('code', 'spool remote pair'), '. Then scan the code or type it here.'),
    h('form', {
      async onsubmit(event) {
        event.preventDefault()
        if (button.ariaDisabled) return
        button.ariaDisabled = 'true'; error.textContent = ''
        try {
          const { token, factory } = await api('pair', { code: input.value, name: name.value, attempt })
          use(token)
          keep(factory)
          start()
        } catch (err) { error.textContent = trouble(err) } finally { button.ariaDisabled = null }
      },
    }, h('label', { for: 'code' }, 'Code'), input, h('label', { for: 'name' }, 'Name for this phone'), name, error, button)))
}

// ---- Shell ----
const tabs = { now: 'Home', inbox: 'Inbox', jobs: 'Jobs', usage: 'Usage', leader: 'Leader' }
const head = h('header'), view = h('main', { tabindex: -1 }), dock = h('div.dock'), bar = h('nav', { 'aria-label': 'Views' })
// What an open job or the leader reads with every look, and what draws the job.
let read, paint
function start() {
  app.replaceChildren(head, view, h('div.foot', dock, bar))
  const before = sessionStorage.getItem('spool.tab')
  sessionStorage.removeItem('spool.tab')
  show(before in tabs ? before : 'now')
  view.focus()
  poll()
  listen().catch(() => {})
}
function show(next) {
  tab = next; read = paint = null; sure = ''
  view.replaceChildren(); dock.replaceChildren()
  view.ariaLabel = tabs[tab]
  scrollTo(0, 0)
  if (tab === 'leader') leaderView()
  if (tab === 'usage') costView()
  draw()
}

// Every look plans the next one, so a shift started here is followed at once.
let timer, latest
async function poll() {
  try { if (device && !document.hidden && await look()) await read?.() } finally {
    clearTimeout(timer)
    timer = setTimeout(poll, data?.queue.consumer_active ? 2000 : 5000)
  }
}
addEventListener('visibilitychange', poll)
addEventListener('visibilitychange', () => document.hidden || arrived())
ononline = poll
async function look() {
  const mine = latest = {}
  try {
    const next = await api('state'), before = data
    // Only the last look counts, whatever comes in after it.
    if (mine !== latest) return
    if (renew(next.page)) return
    data = next; problem = ''
    keep(data.factory)
    // Elapsed times follow the computer's clock, which may differ from this one.
    skew = next.as_of - Date.now() / 1000
    if (before) news(before)
    if (localStorage.getItem('spool.told')) navigator.setAppBadge?.(data.inbox.entries.length).catch(() => {})
    // Home is the opening view. The inbox badge and Home reminder keep decisions visible.
    // A reader who chose another view stays there, including after a long absence.
    if (tab === 'leader' && !data.can.leader) show('now')
    else draw()
    return true
  } catch (err) {
    if (mine !== latest || !device) return
    problem = trouble(err)
    draw()
  }
}
let made
/** Another Spool answers by now, and this page may not understand what that says. So it begins anew, in the
 * same view, once nobody types or has a sheet open. What was typed is kept anyway. */
function renew(page) {
  made ??= page
  if (page === made || sending || document.querySelector('dialog') || document.activeElement?.matches('input, textarea, select')) return false
  sessionStorage.setItem('spool.tab', tab)
  location.reload()
  return true
}
/** Say once what agents finished and what needs the person. */
function news(before) {
  const told = {}, ended = data.jobs.filter(({ id, status, updated_at }) => {
    const was = before.jobs.find(j => j.id === id)
    // A job that was not listed is news only if it changed since.
    return group(status) === 'Finished' && status !== 'cancelled' && (was ? group(was.status) !== 'Finished' : updated_at >= before.as_of)
  })
  for (const { id, status } of ended) (told[pretty(status)] ??= []).push(jobName(id))
  // One that failed asks what to do with it as well. That is the same news.
  const asks = data.inbox.entries.filter(e => !before.inbox.entries.some(b => b.id === e.id) && !ended.some(j => j.id === e.job))
  if (asks.length) told['Needs you'] = asks.map(e => e.job ? jobName(e.job) : e.ask)
  const words = Object.entries(told).map(([word, all]) => word + ': ' + (all.length > 3 ? count(all.length, word === 'Needs you' ? 'thing' : 'job') : all.join(', '))).join('. ')
  // Nothing lies over the question that somebody reads.
  if (words) tell(words, tab === 'inbox' && 'heard')
  // A turn of the leader has no job, and can begin and end between two looks.
  const turns = runs => runs.filter(r => r.run.startsWith('lead-') && r.status !== 'running')
  const end = turns(data.runs).find(r => !turns(before.runs).some(b => b.run === r.run))
  if (end) tell(end.status === 'verified' ? 'The leader answered' : 'The leader gave no answer', tab === 'leader' && 'heard')
}

setInterval(() => {
  if (!device) return
  const old = app.classList.contains('offline')
  drawHead()
  // A delayed request crosses the freshness boundary before it replies. Home must
  // stop presenting its last snapshot as current even in that interval. The report on
  // a persistent agent can end there too.
  if (data && (old !== app.classList.contains('offline') || tab === 'now' && mates().filter(m => m.on).length !== reports)) {
    if (tab === 'now') put(view, drawNow())
    if (tab === 'jobs') put(view, drawJobs())
    if (tab === 'leader') paint?.()
  }
  for (const el of document.querySelectorAll('[data-since]')) el.textContent = since(el.dataset.since)
}, 1000)

const calls = () => data.runs.flatMap(run => run.calls.map(call => ({ run, call })))
const open = () => calls().filter(({ call }) => call.outcome === 'working')
function state() {
  const q = data.queue
  return q.stopping ? ['Stopping', 'warn'] : q.paused ? ['Paused', 'warn'] : q.consumer_active ? [open().length ? 'Working' : 'Listening', 'live'] : ['Idle', '']
}

let gone = false
function drawHead() {
  const old = data ? late() > LATE : !!problem, away = old && !!problem
  const [label, tone] = away ? ['Offline', 'bad'] : old || !data ? ['Connecting', ''] : state()
  put(head, h('img', { src: '/spool.svg', width: 28, height: 28, alt: 'Spool' }), h('strong', data?.name ?? 'Spool'),
    h('span.state.' + tone, h('i'), label),
    data && old && h('p.notice', (away ? problem + '. ' : '') + 'What you see is ' + duration(late()) + ' old.'))
  app.classList.toggle('offline', old)
  // The notice counts on, so only the change is said.
  if (away !== gone) tell((gone = away) ? problem : 'Connected again', 'heard')
}
function draw() {
  drawHead()
  put(bar, Object.entries(tabs).filter(([id]) => id !== 'leader' || data?.can.leader).map(([id, label]) =>
    h('button', { 'aria-current': id === tab && 'page', onclick() { if (tab !== id) show(id) } }, icon(id, 22), h('span', label),
      id === 'inbox' && data?.inbox.entries.length > 0 && h('b', data.inbox.entries.length))))
  if (!data) put(view, h('p.empty', problem ? problem + '. Trying again.' : 'Reading your fleet…'))
  else if (tab !== 'leader') put(view, { inbox: drawInbox, now: drawNow, jobs: drawJobs, usage: drawUsage }[tab]())
  paint?.()
}

// What cannot be taken back needs a second tap.
let sure = ''
const twice = (name, label, words, kind, go) => h('button', { key: name, class: kind, onclick(e) {
  if (sure === name) { sure = ''; go(e) }
  else { sure = name; tell(words, 'heard') }
  draw()
} }, sure === name ? words : label)

// ---- Inbox ----
// What is asked stays until it is answered, whatever comes in. Then the one after it follows.
let asked, order = [], turned = 0
/** The kinds that somebody wants to see one by one. */
const apart = new Set()
/** Whether one answer can be for both. Two steps of the leader can begin with the same words and go on with others. */
const alike = (a, b) => a.kind === b.kind && (a.kind !== 'step' || a.why === b.why) && (a.all?.ask ?? a.ask) === (b.all?.ask ?? b.ask) && a.answers.map(x => x.label).join() === b.answers.map(x => x.label).join()
/** The question, and what else an agent said with it. Everybody else's words are Spool's own. */
function parts({ kind, ask }) {
  const own = { question: /^[^?]{1,200}\?/, message: /^.{1,200}?[.!?](?=\s|$)/ }[kind]
  if (!own) return [ask]
  const [first] = own.exec(ask) ?? [ask]
  return [first, ask.slice(first.length).trim()]
}
/** Who asks, the tool that it needs, or whose job it is. */
function about({ from, provider, job }) {
  const id = from ?? provider ?? data.jobs.find(j => j.id === job)?.writer
  return id && id !== 'leader' ? [mark(id, 24), id === 'agent' ? 'An agent' : workerName(id)] : [h('img', { src: '/spool.svg', width: 24, height: 24, alt: '' }), id && 'Leader']
}
function drawInbox() {
  const groups = [], { entries, done, always } = data.inbox
  for (const e of entries) {
    const like = !apart.has(e.kind) && groups.find(([x]) => alike(x, e))
    if (like) like.push(e)
    else groups.push([e])
  }
  const all = groups.flat(), find = id => all.find(e => e.id === id), on = always.filter(k => k.on).length
  const e = [asked, ...order.slice(order.indexOf(asked) + 1)].map(find).find(Boolean) ?? all[0]
  if (e?.id !== asked) { asked = e?.id; turned = Date.now() }
  order = all.map(e => e.id)
  const news = done.map(n => h('p.told.good', { key: n.id }, icon('check', 18), n.says,
    n.undo && h('button.quiet', { onclick: tap => act(tap, 'inbox', { id: n.id, answer: 'undo' }, 'Undone', null, 'heard') }, 'Undo')))
  const own = (all.length > 1 || on > 0) && h('button.quiet', { key: 'own', onclick: byItself }, on ? 'Spool does ' + count(on, 'thing') + ' by itself' : 'What Spool can do by itself')
  const here = localStorage.getItem('spool.told')
  const told = (here || e && (pushes || navigator.standalone === false)) && h('button.quiet', { key: 'tell', onclick: tellMe }, here ? 'You are told on this phone' : 'Tell me when something waits')
  if (!e) return [news, h('p.empty', { key: 'none' }, 'Nothing needs you.'), own, told]
  const pick = id => () => { asked = id; turned = Date.now(); draw(); scrollTo(0, 0); view.focus() }
  return [news, question(e, groups.find(g => g.includes(e)), always.find(k => k.kind === e.kind && !k.on)),
    all.length > 1 && h('section', { key: 'more' }, h('h2', all.length - 1 + ' more'), h('ol.panel', groups.filter(g => !g.includes(e)).map(([x, ...more]) =>
      h('li', { key: x.id }, h('button.line', { key: x.id, onclick: pick(x.id) }, about(x)[0],
        h('span.flow', h('b', more.length && x.all ? x.all.ask : parts(x)[0]), h('small', more.length ? more.length + 1 + ' of them' : x.job ? jobName(x.job) : x.since && ago(x.since)))))))), own, told]
}
/** What goes on for it. A sign-in with a code says on which page to enter that. */
function going({ says }) {
  const page = says.match(/https:\/\/\S+/)?.[0]
  return [h('p.told', { role: 'status' }, h('i.thinking'), page ? says.replace(page, new URL(page).host) : says),
    page && h('div.row', h('a.button', { class: 'primary', href: page, target: '_blank', rel: 'noopener noreferrer' }, 'Open the page'))]
}
function question(one, same, own) {
  // A question about several has only the answers that can be for all of them.
  const many = same.length > 1 && one.all
  const e = many ? { ...one, ...many, text: null, answers: one.answers.map((a, n) => ({ ...a, ...many.answers[n] })).filter(a => !a.open) } : one
  const ids = many ? same.map(x => x.id).join() : one.id
  // What follows from an answer stands below it.
  const way = (key, button, ...then) => h('div.way', { key: 'way' + key }, button, then.some(Boolean) && h('small', then.filter(Boolean).join(' ')))
  const [ask, rest] = parts(e), [picture, name] = about(e), all = same.map(x => x.id).join()
  // A second tap was meant for the question before. What comes next is the answer to a tap, so nothing covers it.
  const give = (ids, answer, done = 'Answered') => tap => Date.now() - turned > 500 && act(tap, 'inbox', { id: ids, answer }, done, null, 'heard')
  const here = a => a.away || a.open === 'job' || e.kind === 'start' && data.can.start
  const press = (a, kind) => a.open?.startsWith('https:') ? h('a.button', { key: e.id + a.id, class: kind, href: a.open, target: '_blank', rel: 'noopener noreferrer' }, a.label) :
    a.id === 'cancel' ? twice(e.id + a.id, a.label, many ? 'Tap again to cancel all ' + same.length : 'Tap again to cancel this job', kind, give(ids, a.id, 'Canceled')) :
    h('button', { key: e.id + a.id, class: kind, onclick: a.open === 'job' ? tap => job(tap, e.job) : a.open ? shift : give(ids, a.id, a.doing) }, a.label)
  const can = e.answers.filter(a => here(a) && a.id !== 'cancel'), first = can.find(a => !a.open), cancel = e.answers.find(a => a.id === 'cancel' && a.away)
  const far = [...new Set(e.answers.filter(a => !here(a)).map(a => '“' + a.label + '”'))].join(' or ')
  // Where words are the real answer, they come first.
  const words = e.text && can.length < 2 && e.kind === 'question'
  const facts = many ? [...same.slice(0, 3).map(x => x.job && h('b', { key: x.id }, jobName(x.job))),
    h('button.quiet', { key: 'each', onclick() { apart.add(e.kind); draw() } }, same.length > 3 ? 'Show all ' + same.length : 'One by one')] : [picture, name, e.job && h('b', jobName(e.job)), e.waiting > (e.job ? 1 : 0) && count(e.waiting, 'job') + (e.waiting === 1 ? ' waits' : ' wait'),
    e.since && now() - e.since > 59 && 'for ' + duration(now() - e.since).split(' ')[0], e.due && h('b.warn', e.due > now() ? 'due in ' + duration(e.due - now()).split(' ')[0] : 'due now')]
  const write = e.text && way('text', h('button', { key: e.id + 'text', class: words && 'primary', onclick: tap => reply(tap, e) }, e.text.label), e.text.then)
  const duet = e.kind === 'page' && e.account === 'claude-duet', duetAt = duet && data.allowances?.['duet-week']?.observed_at
  const failed = duet && e.failed === 'Open the Claude Usage dialog in Chrome and check Accessibility access' ? 'Could not confirm a Claude Duet usage reading. Check access and the Claude Usage page in Chrome.' : e.failed
  return h('section.ask', { key: e.id, 'aria-label': 'Needs you' }, h('h1', { class: rest != null && 'theirs' }, ask), rest && h('p.rest', rest), h('p.soft', e.why),
    h('p.facts', facts.map(x => x && (typeof x === 'string' ? h('span', x) : x))),
    failed && h('p.bad', { role: 'alert' }, 'That did not work: ' + failed),
    duet && h('p.soft', { key: 'duet-read' }, Number.isSafeInteger(duetAt) && duetAt > 0 && duetAt <= data.as_of ? 'Last recorded Duet weekly reading: ' + ago(duetAt) + '. This is not a new reading.' : 'No recorded Duet weekly reading is available in this ledger.'),
    e.doing ? going(e.doing) : [
      h('div.ways', words && write, can.map((a, n) => [way(a.id, press(a, !n && !words && 'primary'), a.then, !n && e.best),
        a === first && same.length > 1 && !many && h('button', { key: 'all', onclick: give(all, a.id) }, '“' + a.label + '” for all ' + same.length)]), !words && write),
      far && h('p.soft', 'Only at your computer: ' + far + '.'),
      e.nothing && h('p.soft', e.nothing),
      own && box(own, 'From now on, ' + own.says[0].toLowerCase() + own.says.slice(1)),
      cancel && way('cancel', press(cancel, 'quiet bad'), cancel.then)])
}
const check = (key, on, words, go) => h('button.quiet', { key, role: 'checkbox', 'aria-checked': on + '', onclick: go }, h('i.box', on && icon('check', 14)), words)
/** A kind that Spool may answer by itself. */
const box = (kind, words) => check('own-' + kind.kind, kind.on, words, e => act(e, 'always', { kind: kind.kind, on: !kind.on }, kind.on ? 'You are asked again' : 'Spool does this from now on'))
function byItself(e) {
  const list = h('div.job')
  sheet(e, 'What Spool does by itself', list, h('p.soft', 'What does not work after three tries comes to you. Sign-ins, keys, spending, messages to others and what may run are always yours.'))
  paint = () => put(list, data.inbox.always.map(kind => box(kind, kind.says)))
  paint()
}
function reply(e, { id, ask, text }) {
  const note = composer(id, 'Send', text.label, 'Your answer…'), dialog = sheet(e, text.label, h('p.goal', ask), note.node)
  note.button.onclick = e => note.box.value.trim() && act(e, 'inbox', { id, text: note.box.value }, 'Answered', () => { note.write(''); dialog.close() })
  note.write(note.box.value)
  note.box.focus()
}

// ---- Told while the page is closed ----
const pushes = 'PushManager' in window && 'serviceWorker' in navigator
let worker, soon
/** The browser may have moved its address since, or the person took the permission back. */
async function listen() {
  if (!pushes) return
  worker = await navigator.serviceWorker.register('/worker.js')
  arrived()
  const known = localStorage.getItem('spool.told'), at = known && await worker.pushManager.getSubscription()
  if (known && at?.endpoint !== known) await tellHere(at)
}
async function tellHere(at) {
  // What wakes up cannot read the key where the page keeps it.
  const kept = await caches.open('spool')
  if (at) await kept.put('/device', new Response(device))
  const told = await api('tell', { endpoint: at?.endpoint ?? '' })
  if (at) localStorage.setItem('spool.told', at.endpoint)
  else {
    localStorage.removeItem('spool.told')
    await kept.delete('/device')
    await (await worker.pushManager.getSubscription())?.unsubscribe()
  }
  return told
}
/** Whoever looks at the page has seen it. */
const arrived = () => worker?.getNotifications?.({ tag: 'inbox' }).then(all => all.forEach(n => n.close())).catch(() => {})
async function subscribe(key) {
  const ask = () => worker.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key })
  // Safari wants this to be the first thing after the tap. One for another
  // computer at this address goes first.
  return ask().catch(async err => {
    const old = err.name === 'InvalidStateError' && await worker.pushManager.getSubscription()
    if (!old) throw err
    await old.unsubscribe()
    return ask()
  })
}
async function tellMe(e) {
  const list = h('div.job'), dialog = sheet(e, 'When something waits', list)
  if (!pushes) return put(list, h('p', 'An iPhone or iPad tells you only from the Home Screen. Tap Share in Safari, then “Add to Home Screen”. Open Spool from there and pair it once more.'))
  let told, why, far
  const change = async (tap, body, done) => {
    const button = tap.currentTarget
    if (button.ariaDisabled) return
    button.ariaDisabled = 'true'
    try { Object.assign(told, await body()); tell(done, 'heard') } catch (err) { if (Notification.permission !== 'denied') tell(trouble(err), 'bad') } finally { button.ariaDisabled = null }
    if (dialog.isConnected) paint()
    draw()
  }
  const set = (tap, body) => change(tap, () => api('tell', body), 'Saved')
  paint = () => {
    const [from, to] = (told?.quiet ?? '22:00-07:00').split('-')
    const hour = (key, words, value) => h('label', words, h('input', { key, type: 'time', value, onchange() {
      const [from, to] = [...list.querySelectorAll('input')].map(i => i.value)
      // The wheel of an iPhone says each hour that it passes.
      clearTimeout(soon)
      if (from && to) soon = setTimeout(set, 700, { currentTarget: {} }, { quiet: from + '-' + to })
    } }))
    put(list, !told ? h('p', why ?? 'One moment…') : Notification.permission === 'denied' ? h('p', 'This phone does not let Spool show it. Allow notifications for Spool in its settings.') : [
      check('on', told.on, 'Tell me on this phone', tap => told.on ? change(tap, async () => ({ ...await tellHere(), on: false }), 'You are not told here any more') :
        change(tap, async () => ({ ...await tellHere(await subscribe(told.key)), on: true }), 'You are told here')),
      told.on && [check('stops', told.about === 'stops', 'Only what a job waits for', tap => set(tap, { about: told.about === 'stops' ? 'everything' : 'stops' })),
        check('quiet', !!told.quiet, 'Quiet hours', tap => set(tap, { quiet: told.quiet ? 'none' : '22:00-07:00' })),
        told.quiet && [h('p.hours', { key: 'hours' }, hour('from', 'From ', from), hour('to', 'to ', to)), far && h('p.soft', { key: 'far' }, far)]],
      h('p.soft', 'One notification for all of it, at most every ten minutes. It says how much waits and of what kind, never what is asked. Hours and choice are the same everywhere.')])
  }
  paint()
  try {
    told = await api('tell')
    // The hours go by the clock of the computer, which can be in another place.
    const [hour, minute] = told.clock.split(':'), there = new Date(), here = new Date()
    there.setHours(hour, minute)
    if (Math.abs(there - here) > 120_000 && Math.abs(there - here) < 86_280_000) far = 'By the clock of your computer. It is ' + time(there / 1000) + ' there now.'
  } catch (err) { why = trouble(err) + '.' }
  if (dialog.isConnected) paint()
}

// ---- Home ----
// These are observed call rows only. Several calls can share a worker ID.
function homeWork(live) {
  const workers = new Map(), by = new Map()
  for (const { call } of live) {
    const id = call.worker
    if (!id) continue
    workers.set(id, (workers.get(id) ?? 0) + 1)
  }
  for (const [id, calls] of workers) {
    const maker = brand(id), key = maker ?? id
    if (!by.has(key)) by.set(key, { id, maker, name: maker === 'zai' ? 'Z.ai' : maker ? names[maker] ?? pretty(maker) : workerName(id), workers: 0, calls: 0 })
    const row = by.get(key)
    row.workers++; row.calls += calls
  }
  return { agents: workers.size, calls: live.length, brands: [...by.values()] }
}
// A persistent agent has a computer of its own. What it left is history. Only the report of its
// owner is about now, and it says itself when it ends. Neither is a call, so neither counts as one.
// While a worker of its own is observed at work, that is what the loop shows of it.
const moods = { waits: 'Waits for you', working: 'Reported work', idle: 'Connected', unseen: 'Not seen for a week' }
let reports = 0
function mates() {
  const rank = m => m.on ? -1 : m.checked_at ? Object.keys(moods).indexOf(m.state) : 9
  const valid = m => { const r = m.activity; return r?.source === 'owner_local' && Number.isSafeInteger(r.at) && Number.isSafeInteger(r.until) && Number.isSafeInteger(data.as_of) && r.at > 0 && r.at <= data.as_of && data.as_of < r.until && r.until === r.at + 120 && now() < r.until }
  const timeInReading = at => Number.isSafeInteger(at) && at > 0 && at <= data.as_of ? at : undefined
  const entries = data.teammates && typeof data.teammates === 'object' && !Array.isArray(data.teammates) ? Object.entries(data.teammates) : []
  return entries.filter(([, m]) => m && typeof m === 'object' && !Array.isArray(m)).map(([id, m]) => ({ ...m, id, seen_at: timeInReading(m.seen_at), checked_at: timeInReading(m.checked_at), name: typeof m.name === 'string' ? m.name : pretty(id), mark: typeof m.mark === 'string' && /^[a-z0-9-]+$/.test(m.mark) ? m.mark : undefined, workers: Array.isArray(m.workers) ? [...new Set(m.workers.filter(w => typeof w === 'string'))] : [], on: valid(m) })).sort((a, b) => rank(a) - rank(b))
}
function homeMates(all, stale) {
  // An age would stand still with the page, a time of day stays true.
  const words = m => m.on ? stale ? 'Last reported working at ' + time(m.activity.at) : 'Reported working ' + ago(m.activity.at) + ', not confirmed by its provider' :
    !m.checked_at ? 'Not looked for yet' : (m.state === 'working' && (m.failed || !Number.isSafeInteger(m.seen_at) || m.seen_at <= 0 || m.seen_at > data.as_of || now() - m.seen_at >= 86400) ? 'Work unconfirmed' : moods[m.state] ?? 'Status unknown') + (Number.isSafeInteger(m.seen_at) && m.seen_at > 0 && m.seen_at <= data.as_of ? ', last sign ' + ago(m.seen_at) : '')
  return all.length > 0 && h('section', { key: 'home-mates', 'aria-label': 'Persistent agents' }, h('h2', 'Persistent agents'),
    h('p.soft.home-host-note', stale ? 'From the last reading. What they do now is unknown.' : 'Known by a last sign or a report, not by a live connection.'),
    h('ul.panel.home-mates', all.map(m => h('li', { key: m.id }, logo(m.mark, 24), h('div', h('b', m.name), h('p', { class: m.on && !stale ? 'live' : 'soft' }, words(m)))))))
}
// The two o’s of the official wordmark, with its exact crossing and colors.
// The marks are complete vector assets, not crops or a second usage data source.
const HOME_FRONT = 'M242 63A39 39 0 1 0 274.36 123.77L303.64 80.23A39 39 0 1 1 336 141'
const HOME_BACK = 'M242 63A39 39 0 0 1 274.36 80.23L303.64 123.77A39 39 0 0 0 336 141'
const HOME_BEADS = [[242,63], [221.15,134.96], [296.89,90.27], [373.46,91.15]]
// This preference controls only the illustration, never the factory or its work.
let homeMotionPaused = false
function homeLoop({ agents, brands }, own, stale) {
  const mayMove = !stale && agents + own.length > 0
  // A report always has a place, and never takes all of them from observed work.
  const seats = own.slice(0, Math.max(1, HOME_BEADS.length - brands.length)), beads = [...brands.slice(0, HOME_BEADS.length - seats.length), ...seats]
  return h('div.home-loop', { key: 'home-loop', class: mayMove && !homeMotionPaused ? 'moving' : '' },
    s('svg.home-thread', { viewBox: '190 50 198 104', role: 'img', 'aria-label': stale ? 'Factory loop, last observed work' : 'Factory loop, ' + count(agents, 'agent') + ' observed working' + (own.length ? ', ' + count(own.length, 'persistent agent') + ' reported working' : '') },
      s('defs', s('mask', { id: 'home-crossing', maskUnits: 'userSpaceOnUse', x: 190, y: 50, width: 198, height: 104 },
        s('path', { fill: '#fff', d: 'M190 50h198v104H190Z' }), s('path', { d: HOME_FRONT, fill: 'none', stroke: '#000', 'stroke-width': 35 }))),
      s('path.home-rear', { d: HOME_BACK, mask: 'url(#home-crossing)', fill: 'none', 'stroke-width': 26 }),
      s('path.home-front', { d: HOME_FRONT, fill: 'none', 'stroke-width': 26 }),
      s('path.home-motion', { d: HOME_BACK, mask: 'url(#home-crossing)', fill: 'none', 'stroke-width': 26 }),
      s('path.home-motion.front', { d: HOME_FRONT, fill: 'none', 'stroke-width': 26 }),
      beads.map(({ id, maker, mark = maker, name, workers, on }, n) => {
        const [x, y] = HOME_BEADS[n], left = on ? -5 : -10
        return s('g.home-bead.bead-' + n, { key: on ? 'mate ' + id : id, class: on && 'reported', transform: `translate(${x} ${y})` },
          s('title', name + ': ' + (on ? stale ? 'last reported working' : 'reported working' : count(workers, 'agent') + (stale ? ' last observed' : ' observed working'))),
          s('rect', { x: -13, y: -8, width: 26, height: 16, rx: 8 }),
          mark ? s('image.mark.' + mark, { href: '/brands/' + mark + '.svg', x: left, y: -5, width: 10, height: 10 })
            : s('svg', { x: left, y: -5, width: 10, height: 10, viewBox: '0 0 24 24' }, s('path.icon', { d: paths.chip })),
          !on && s('text', { x: 6, y: 3, 'text-anchor': 'middle', 'font-size': workers > 9 ? 7 : 8, 'font-weight': 650 }, workers > 99 ? '99+' : String(workers)))
      })),
    own.length > 0 && h('p.soft.home-loop-note', { key: 'reported' }, 'Dashed marks: reports from your computer, not observed jobs.'),
    brands.length + own.length > HOME_BEADS.length && h('p.soft.home-loop-note', { key: 'more' }, 'The loop shows four marks. All are listed below.'),
    brands.length > 0 && h('ul.home-marks', { 'aria-label': stale ? 'Agents last observed working' : 'Agents observed working' },
      brands.map(({ id, name, workers, calls }) => h('li', { key: id }, mark(id, 20), h('span', name), h('b', workers === calls ? String(workers) : count(workers, 'agent') + ', ' + count(calls, 'call'))))),
    mayMove && h('button.home-motion-toggle', { key: 'home-motion', type: 'button', onclick() {
      homeMotionPaused = !homeMotionPaused
      put(view, drawNow())
    } }, homeMotionPaused ? 'Play loop animation' : 'Pause loop animation'))
}
// A configured host groups its workers; the reading does not prove where a call ran.
function projectRoster(snapshot, { stale = true } = {}) {
  const dictionary = value => value !== null && typeof value === 'object' && !Array.isArray(value)
  if (!dictionary(snapshot?.workers) || !dictionary(snapshot?.computers) || !Array.isArray(snapshot?.runs))
    return { status: 'unavailable', groups: [], observedAgents: null, observedCalls: null }
  const hosts = new Map(Object.keys(snapshot.computers).sort().map(id => [id, { id, workers: [] }]))
  const unassigned = { id: null, workers: [] }, active = new Map()
  for (const run of snapshot.runs) {
    if (!Array.isArray(run?.calls)) return { status: 'unavailable', groups: [], observedAgents: null, observedCalls: null }
    for (const call of run.calls) {
      if (call?.outcome !== 'working') continue
      if (typeof call.worker !== 'string' || !call.worker) return { status: 'unavailable', groups: [], observedAgents: null, observedCalls: null }
      active.set(call.worker, (active.get(call.worker) ?? 0) + 1)
    }
  }
  const configured = new Map(Object.entries(snapshot.workers))
  for (const id of [...new Set([...configured.keys(), ...active.keys()])].sort()) {
    const worker = configured.get(id)
    const peer = dictionary(worker) ? worker.peer ?? 'local' : null
    const n = active.get(id) ?? 0
    const group = hosts.get(peer) ?? unassigned
    group.workers.push({ id, configured: configured.has(id), activeCalls: n,
      state: n ? stale ? 'last-seen-working' : 'observed-working' : stale ? 'unknown' : 'not-observed' })
  }
  const groups = [...hosts.values(), ...(unassigned.workers.length ? [unassigned] : [])].map(group => ({
    ...group, configured: group.workers.filter(w => w.configured).length,
    observedAgents: group.workers.filter(w => w.activeCalls > 0).length,
    observedCalls: group.workers.reduce((n, w) => n + w.activeCalls, 0)
  }))
  return { status: stale ? 'stale' : 'fresh', groups, observedAgents: active.size,
    observedCalls: [...active.values()].reduce((n, calls) => n + calls, 0) }
}

function homeHosts(stale) {
  const roster = projectRoster(data, { stale })
  const words = ({ observedAgents, observedCalls }) => observedCalls
    ? (stale ? 'Last seen: ' : 'Observed: ') + count(observedAgents, 'agent') + ' on ' + count(observedCalls, 'call') + (stale ? '. Current work unknown.' : '.')
    : stale ? 'Current work unknown.' : 'No working call observed.'
  return h('section', { key: 'home-hosts', 'aria-label': 'Configured host groups' }, h('h2', 'Configured hosts'),
    h('p.soft.home-host-note', 'Workers grouped by configured host, not where a call ran.'),
    roster.status === 'unavailable' ? h('p.soft', 'Host grouping unavailable in this reading.') :
    !roster.groups.length ? h('p.soft', 'No configured hosts in this reading.') :
      h('ul.panel.home-hosts', roster.groups.map(group => h('li', { key: group.id ?? 'unassigned' },
        h('b', group.id === null ? 'Unmapped host' : group.id === 'local' ? 'Local configuration' : group.id),
        h('small.soft', count(group.configured, 'configured worker')), h('p', words(group))))))
}
function homeInbox(stale) {
  const n = data.inbox.entries.length
  const words = (stale ? 'Last reading: ' : '') + count(n, 'item') + ' waiting for you'
  return n > 0 && h('button.home-inbox', { key: 'home-inbox', 'aria-label': words + '. Open inbox', onclick() { show('inbox'); view.focus() } },
    icon('inbox', 22), h('span', h('b', words), h('small', 'Open inbox')))
}
function drawNow() {
  const q = data.queue, live = open(), sum = name => groups[name].reduce((n, state) => n + (q.counts[state] ?? 0), 0)
  const waiting = sum('Waiting'), done = q.counts.verified, stale = late() > LATE, work = homeWork(live), others = mates(), own = others.filter(m => m.on && !live.some(({ call }) => m.workers.includes(call.worker)))
  reports = others.filter(m => m.on).length
  const title = stale ? 'Last observed work' : work.agents ? count(work.agents, 'agent') + ' working' : own.length ? 'Local activity' : q.consumer_active ? 'Listening for work' : q.paused ? 'Paused' : 'No work observed'
  // Verdicts and changes that the loop refused passed their checks as well.
  const facts = [done && count(done, 'verified job'), waiting && waiting + ' waiting'].filter(Boolean).join(', ') ||
    (live.length || data.jobs.length ? 'No verified jobs yet' : 'Add a job from your computer to begin')
  // Once Spool cannot help itself, it is in the inbox.
  const disks = !data.inbox.entries.some(e => e.kind === 'disk') && Object.values(q.storage ?? {}).map(hold => hold.words).join(' ')
  return [
    data.still?.length > 0 && h('p.notice', { key: 'still' }, data.still.map(row => row.says).join(' ')),
    h('section.hero', h('h1', title), h('p', facts),
      stale ? h('p.warn', 'Current work is unknown. Last seen: ' + count(work.agents, 'agent') + ' on ' + count(work.calls, 'call') + '.' + (own.length ? (work.agents ? ' Also last' : ' Last') + ' reported: ' + count(own.length, 'persistent agent') + '.' : '')) :
        work.agents !== work.calls && h('p', count(work.calls, 'call') + ' observed working.'),
      !stale && own.length > 0 && h('p', 'Your computer ' + (work.agents ? 'also ' : '') + 'reports ' + count(own.length, 'persistent agent') + ' working.'),
      homeInbox(stale), homeLoop(work, own, stale), controls()),
    data.elsewhere && h('p.soft', { key: 'elsewhere' }, data.elsewhere + ' Open it in Spool on your computer.'),
    h('p', { key: 'companion' }, h('a.button', { href: '/companion' }, 'Companion')),
    disks && h('p.notice', { key: 'disks' }, disks),
    live.length > 0 && h('section.cards', { key: 'live', 'aria-label': stale ? 'Last observed calls' : 'Working now' }, live.map(({ run, call }) => h('article.panel', { key: run.run }, mark(call.worker, 32),
      h('div.flow', h('div', h('b', workerName(call.worker)), h('p', call.role === 'reader' ? 'Reviewing ' : 'Writing ', run.run.startsWith('lead-') ? 'a leader reply' : jobName(run.job ?? run.run))),
        h('time', { 'data-since': call.start }, since(call.start))),
      run.job && h('button', { key: run.job, 'aria-label': 'Steer ' + jobName(run.job), onclick: e => job(e, run.job) }, icon('note', 16), 'Steer')))),
    homeMates(others, stale), homeHosts(stale), shipping(), lanes(stale), q.awake && awake(q.awake), story(),
  ]
}
function awake({ here, hosts }) {
  const all = [here, ...Object.values(hosts)], held = all.filter(x => x === 'held').length
  const rest = all.filter(x => !['held', 'starting', 'allowed'].includes(x)).length
  return held > 0 && h('p.awake', { key: 'awake' }, icon('cup', 17), 'Keeping ' + count(held, 'computer') + ' awake' + (rest ? '. ' + rest + ' may sleep' : ''))
}
function controls() {
  const q = data.queue, run = (action, done) => e => act(e, 'queue', { action }, done)
  const row = (name, label, go, kind, more) => h('div.row', h('button', { class: kind, onclick: go }, icon(name, 18), label), more)
  const stop = q.consumer_active && twice('stop', [icon('stop', 18), 'Stop'], 'Tap again to stop', null, run('checkpoint', 'Stopping after the current step'))
  return q.stopping ? h('p.soft', 'Finishing the current step, then stopping.') :
    q.paused ? row('play', 'Resume', run('resume', 'The queue is open again'), 'primary', stop) :
    stop ? row('pause', 'Pause', run('pause', 'No new work will start'), null, stop) :
    data.can.start ? row('play', 'Start work', shift, 'primary') : h('p.soft', 'Start work from your computer.')
}
function shift(e) {
  const dialog = sheet(e, 'Start work', h('p.soft', 'Agents use the workers and spending limits already set on your computer.'),
    h('div.choices', [0, 1, 4, 8, 12, 24].filter(n => n <= data.can.start.max_hours).map(hours =>
      h('button', { onclick: e => act(e, 'start', { hours }, 'Work started', () => dialog.close()) }, hours ? 'For ' + count(hours, 'hour') : 'Until the queue is empty'))))
}

/** What the improvement loop released last and what waits, once it ships by itself. */
function shipping() {
  const loop = data.improve
  if (!loop) return
  // Without GitHub it keeps its changes on a branch of its own.
  const { last, waits = [], landed, paused } = loop, url = webLink(loop.url ?? '')
  const part = (title, note, all) => h('div', { key: title }, h('h3', title + ' ', h('span', note)),
    h('ul', all.slice(0, 3).map(text => h('li', text))), all.length > 3 && h('p', 'And ' + (all.length - 3) + ' more'))
  const bad = loop.stage === 'failing' ? 'A check failed on GitHub. ' + (paused ? 'The fix waits until you continue.' : 'The next change has to fix it.') :
    loop.stage === 'closed' ? 'The pull request was closed. The next change opens a new one.' :
    loop.trouble && (loop.releasing ? 'The release' : 'The last step') + ' failed. Run spool improve status on your computer to see why.'
  const doing = !loop.running ? 'The loop is not running. Start it on your computer.' : paused ? 'Paused. What was accepted still goes out.' :
    landed != null ? count(landed, 'change') + ' so far, on a branch of its own.' :
    loop.releasing ? 'The release is running.' : loop.queued ? 'It waits in GitHub’s merge queue.' : loop.stage === 'checking' ? 'Checks are running on GitHub.' : !waits.length && 'Nothing waits to go out.'
  return h('section', { key: 'ship' }, h('h2', 'Improving'), h('div.panel.ship',
    last && part(last.released ? 'Released last' : 'Merged last', ago(last.at), last.titles),
    waits.length > 0 && part('Waiting', waits.length, waits),
    h('div', bad && h('p.warn', bad), doing && h('p', doing),
      url && ['checking', 'failing'].includes(loop.stage) && h('a', { href: url, target: '_blank', rel: 'noopener noreferrer' }, 'Pull request ' + loop.number),
      h('button.wide', { onclick: e => act(e, 'improve', { paused: !paused }, paused ? 'Improving again' : 'Improving is paused') },
        icon(paused ? 'play' : 'pause', 18), paused ? 'Continue improving' : 'Pause improving'))))
}

function outcome(run, call) {
  if (['working', 'lost'].includes(call.outcome)) return call.outcome
  if (call.outcome !== 'replied') return 'stopped'
  return (call.role === 'writer' && run.marks.find(m => m.step === call.step && ['passed', 'failed'].includes(m.kind))?.kind) || 'replied'
}
const legend = ['working', 'passed', 'failed', 'replied', 'stopped', 'lost']
function lanes(stale) {
  // The chart ends at the computer's observed reading, not the phone's clock.
  // Use (from, at]: a call ending at the left edge has no time in this hour.
  const at = data.as_of, from = at - 3600, by = {}, used = new Set()
  const label = kind => stale && kind === 'working' ? 'last seen working' : kind
  for (const { run, call } of calls()) {
    if (!Number.isFinite(call.start) || call.start > at || call.end != null &&
        (!Number.isFinite(call.end) || call.end <= from || call.end < call.start || call.end > at)) continue
    const kind = outcome(run, call), start = Math.max(0, (call.start - from) / 36), end = call.end == null ? 100 : Math.min(100, (call.end - from) / 36)
    used.add(kind)
    ;(by[call.worker] ??= []).push([kind, `left:${Math.min(start, 98.5)}%;width:${Math.max(1.5, end - start)}%`])
  }
  return used.size > 0 && h('section', { key: 'hour' }, h('h2', stale ? 'Hour before last reading' : 'Last hour'), h('div.panel.lanes',
    Object.entries(by).map(([worker, all]) => h('div.lane', mark(worker, 20), h('small', workerName(worker)),
      h('div', { role: 'img', 'aria-label': legend.map(k => all.filter(([kind]) => kind === k).length + ' ' + label(k)).filter(t => t[0] > 0).join(', ') },
        all.map(([kind, style]) => h('i.' + kind, { style }))))),
    h('div.scale', h('span', time(from)), h('span', stale ? 'Reading ' + new Date(at * 1000).toLocaleString([], { dateStyle: 'short', timeStyle: 'short' }) : 'Now')),
    h('div.legend', legend.filter(k => used.has(k)).map(k => h('span', h('i.' + k), pretty(label(k)))))))
}
const line = (key, id, picture, text, at) => h('li', { key }, h('button.line', { key: id, onclick: e => job(e, id) }, picture, h('span.flow', h('span', text), h('time', at))))
const marks = { passed: ['check', 'good', ' passed its checks'], failed: ['close', 'warn', ' failed its checks'], handoff: ['move', '', ' moved to '], paused: ['pause', '', ' paused'] }
function story() {
  const all = data.runs.flatMap(run => run.job ? run.marks.map(m => ({ ...m, id: run.job })) : []).sort((a, b) => b.at - a.at).slice(0, 12)
  return all.length > 0 && h('section', { key: 'story' }, h('h2', 'What happened'), h('ol.panel.story', all.map(({ at, id, kind, worker }) => {
    const [name, tone, words] = marks[kind] ?? marks.paused
    return line(at + kind + id, id, h('i.' + tone, icon(name, 14)), [h('b', jobName(id)), words, kind === 'handoff' && workerName(worker ?? '')], time(at))
  })))
}

// ---- Jobs ----
const groups = { Working: ['running'], Waiting: ['held', 'queued', 'blocked', 'paused', 'uncertain', 'interrupted'], Finished: [] }
const group = status => Object.keys(groups).find(name => groups[name].includes(status)) ?? 'Finished'
const tone = status => ({ verified: 'good', failed: 'bad', abandoned: 'bad', running: 'live', queued: 'live' })[status] ?? (group(status) === 'Finished' ? '' : 'warn')
function drawJobs() {
  const stale = late() > LATE, listed = data.jobs.length
  const scope = h('p.soft', { key: 'job-scope' }, (stale ? 'Last reading: showing ' : 'Showing ') + count(listed, 'listed job') + ' for this factory. The list holds at most 60 jobs. Queue totals on Home can include eligible work beyond this list.')
  if (!listed) return [scope, h('p.empty', 'No jobs are listed for this factory.')]
  return [scope, ...Object.keys(groups).map(title => {
    const jobs = data.jobs.filter(j => group(j.status) === title)
    return jobs.length > 0 && h('section', { key: title }, h('h2', title + ' ', h('span', jobs.length)), h('ol.panel.jobs', jobs.map(j => {
      const who = j.calling?.workers[0] ?? j.writer
      return line(j.id, j.id, who ? mark(who, 24) : h('i.nobody'),
        [h('b', jobName(j.id)), h('small.' + tone(j.status), pretty(j.status) + (j.notes ? ', ' + count(j.notes, 'note') : ''))], pretty(ago(j.updated_at)))
    })))
  })]
}
// When a sheet closes, what it came from has the focus and its place again.
function sheet({ currentTarget: from }, title, ...kids) {
  const was = top(from), dialog = h('dialog', { 'aria-label': title, onclick(e) { if (e.target === dialog) dialog.close() }, onclose() { dialog.remove(); read = paint = null; sure = ''; refocus(from); if (from.isConnected) scrollBy(0, top(from) - was) } },
    h('div.sheet', h('div.sheetHead', h('h2', title), h('button.round.soft', { 'aria-label': 'Close', onclick: () => dialog.close() }, icon('close'))), kids),
    h('div.toasts', { role: 'log' }))
  document.body.append(dialog)
  dialog.showModal()
  return dialog
}
// The phone keeps what was not sent, whatever happens to the page.
function composer(id, name, label, hint) {
  let long = 0
  const draft = 'spool.draft.' + id
  const button = h('button.round.primary', { 'aria-label': name }, icon('send'))
  const box = h('textarea', { rows: 1, placeholder: hint, 'aria-label': label, oninput: () => write(box.value) })
  function write(text) {
    if (box.value !== text) box.value = text
    if (text) localStorage.setItem(draft, text)
    else localStorage.removeItem(draft)
    button.ariaDisabled = text.trim() ? null : 'true'
    // Safari only learned `field-sizing` in version 26. Measuring from the start
    // can move the sheet, so only a shorter text does it.
    if (text.length < long) box.style.height = ''
    long = text.length
    if (box.scrollHeight) box.style.height = box.scrollHeight + 'px'
  }
  write(localStorage.getItem(draft) ?? '')
  return { box, button, write, node: h('div.compose', box, button) }
}
// Each try at a job, and what its check said.
const tried = t => t.passed ? 'Its check passed' : t.passed === false ? 'Its check failed' : t.outcome === 'working' ? 'At work' :
  { runs: 'Its check runs', broke: 'Its check broke', asked: 'It asked something', cut: 'Spool stopped before its check had ended' }[t.check] ??
  'It gave no answer' + (t.why ? ': ' + t.why.replace(/\.$/, '') : '')
const noteState = { waiting: 'Waiting for the next agent call', too_large: 'Too large for this agent', unread: 'The job ended before any agent read it' }
function job(e, id) {
  const about = h('div.job'), more = h('div.job'), note = composer(id, 'Send note', 'Note to this job’s agents', 'Tell the agents something…')
  const dialog = sheet(e, jobName(id), about, note.node, more)
  let found, words = 'Reading this job…'
  const redraw = () => {
    const row = data?.jobs.find(j => j.id === id), notes = found?.notes.notes ?? []
    const leftOff = { interrupted: 'The queue stopped in the middle', uncertain: 'An agent call broke off' + (row?.pending ? ', and the agent may still work' : '') }[row?.status]
    const open = found ? found.notes.open && found.notes.remaining : row && group(row.status) !== 'Finished'
    // The box stays where it is, so a refresh never interrupts typing.
    note.node.hidden = !open && !note.box.value
    put(about,
      row && h('p.status.' + tone(row.status), h('i'), pretty(row.status), row.calling && ', ' + workerName(row.calling.workers[0]) + ' is on it'),
      row?.cancels && h('p.soft', 'It is canceled once its agent has ended.'),
      leftOff && !row.cancels && h('p.soft', leftOff + (data.queue.consumer_active ? '. The queue goes on' : '. Start work to go on') + ' with this job' + (row.until > now() ? ' in ' + duration(row.until - now()) + ' at the latest.' : '.')),
      found ? [h('p.goal', found.goal), h('p.soft', count(found.files, 'file') + ' in scope')] : h('p.soft', words),
      found?.tries?.length > 0 && h('ul.notes', { 'aria-label': 'Tries' }, found.tries.map(t => h('li', h('p', tried(t) + '.'), h('small', workerName(t.worker) + ', ' + ago(t.at))))),
      notes.length > 0 && h('ul.notes', notes.map(n => h('li', h('p', n.text),
        h('small', n.state === 'sent' ? 'Read by ' + [...new Set(n.recipients.map(r => workerName(r.worker)))].join(', ') : noteState[n.state])))))
    put(more,
      open && h('p.soft', 'Agents see a note at their next call, not in the middle of one.'),
      row?.status === 'held' && !row.pending && h('button.wide', { key: 'retry', onclick: e => act(e, 'queue', { action: 'retry', id }, 'Back in the queue', () => dialog.close()) }, 'Try again'),
      row && !row.cancels && (row.status === 'running' || !row.pending && groups.Waiting.includes(row.status)) && twice('cancel', 'Cancel job', 'Tap again to cancel this job', 'wide bad',
        e => act(e, 'queue', { action: 'cancel', id }, row.status === 'running' ? 'It is canceled once its agent has ended' : 'Job canceled', () => dialog.close())))
  }
  note.button.onclick = e => {
    const text = note.box.value
    if (text.trim()) act(e, 'note', { id, text }, 'Note saved for the next agent call', () => note.box.value === text && note.write(''))
  }
  paint = redraw
  read = async () => {
    try { found = await api('jobs/' + id) } catch (err) { words = err instanceof Refused ? 'Your computer cannot read this job. Look there for the reason.' : trouble(err) + '. Trying again.' }
    redraw()
  }
  redraw()
  note.write(note.box.value)
  read()
}

// ---- Usage ----
function left(w) {
  const at = now()
  if (w.failed || w.expired || [w.valid_until, w.reset_at, w.expires_at].some(t => t <= at)) return null
  if (w.observed_remaining_bps != null) return w.observed_remaining_bps / 100
  return w.kind !== 'observed' && w.used != null && w.limit > 0 ? Math.max(0, 100 - w.used * 100 / w.limit) : null
}
// Thread thickness is the reading, as in the app. An older one is pale, and a
// missing one shows a bare, dashed core.
function gauge(share, old) {
  const half = 7.5 + share * .155
  return s('svg.gauge' + (share == null ? '.unread' : old ? '.old' : ''), { viewBox: '0 0 60 66', 'aria-hidden': 'true' },
    s('rect.core', { x: 24, y: 9, width: 12, height: 48 }),
    share > 0 && s('g.thread', [0, 1, 2, 3, 4, 5, 6].map(i => s('rect', { x: 30 - half, width: half * 2, y: 12.4 + i * 6.1, height: 5, rx: 2.5, transform: `rotate(-5 30 ${14.9 + i * 6.1})` }))),
    [2, 56.5].map(y => s('rect.flange', { x: 3, y, width: 54, height: 7.5, rx: 3.75 })))
}
// The app's order, each maker with the marks that belong to it.
const makers = [['Anthropic', 'anthropic', 'claude'], ['OpenAI', 'openai', 'codex'], ['Google', 'gemini', 'antigravity'], ['xAI', 'xai', 'grok'], ['Cognition', 'devin'], ['Z.ai', 'zai'], ['Other providers'], ['Local models']]
const number = n => n.toLocaleString([], { maximumFractionDigits: 1 })
const size = n => n >= 2 ** 40 ? number(n / 2 ** 40) + ' TiB' : number(n / 2 ** 30) + ' GiB'
const percent = n => (n < 10 ? number(n) : Math.round(n)) + '%'

/** One limit of a plan: the last reading, how old it is and why there is no newer one. */
function reading(id, w) {
  const at = now(), fresh = left(w), end = w.reset_at ?? w.expires_at, known = w.observed_remaining_bps, over = w.expires_at <= at
  const share = fresh ?? (known == null || over ? null : known / 100)
  // The end that such a reading names only stands in. An older engine does not say so.
  const idle = w.unbegun && 'Its time begins with the first request.'
  return {
    ...meter(id), share, old: fresh == null,
    value: over ? 'Ended' : share == null ? 'No reading yet' : percent(share), rest: share != null && ' left',
    when: over ? ago(w.expires_at) : fresh == null ? w.observed_at && 'Read ' + ago(w.observed_at) : idle ? 'Has not started' : end == null ? 'No reset date' : (w.reset_at ? 'Resets in ' : 'Ends in ') + duration(end - at),
    why: over ? '' : fresh != null ? idle : w.error === 'disabled by provider' ? 'Another limit of this plan is used up. This one waits for its reset.' :
      w.error === 'collector unavailable' ? 'The last check failed.' :
      w.error && !/^(missing|stale) /.test(w.error) ? pretty(w.error) + '.' :
      share != null ? idle || end <= at && 'It has reset since.' :
      w.reads ? 'Spool reads it when agents work, or when you check usage on your computer.' : 'It needs a usage reader on your computer. None has reported yet.',
  }
}
/** A plan that nothing reads is only held by the limit it was given here. */
function own(id, g, users) {
  // The largest number the engine can hold stands for no limit.
  const none = g.limit <= 0 || g.limit >= 2 ** 32 - 1
  return {
    name: users.length > 1 ? meter(id).name : workerName(users[0].id), share: none ? undefined : g.remaining * 100 / g.limit,
    value: none ? 'No limit set' : number(g.remaining), rest: !none && ' of ' + number(g.limit) + ' left',
    when: !none && 'Your limit for Spool' + (g.expires_at ? ', ends in ' + duration(g.expires_at - now()) : ''),
    why: users[0].billing !== 'local' && 'Nothing reads the plan itself yet.',
  }
}
function computer([id, c]) {
  const agents = Object.values(data.workers).filter(w => (w.peer ?? 'local') === id).length
  return {
    id, picture: icon('laptop', 34), name: id === 'local' ? 'Main computer' : id, value: count(agents, 'agent'),
    when: [c.cpu_busy_bps != null && 'CPU ' + percent(c.cpu_busy_bps / 100), c.ram_available_bytes != null && size(c.ram_available_bytes) + ' memory free',
      c.disk_free_bytes != null && size(c.disk_free_bytes) + ' disk free'].filter(Boolean).join(', '),
    why: [c.failed && 'The last check failed.', c.observed_at ? 'Read ' + ago(c.observed_at) + '.' : !c.failed && 'Not checked yet. Open Compute on your computer to look.'].filter(Boolean).join(' '),
  }
}
// The computer adds it up from the runs of a day, so it is read only once a minute.
let cost
function costView() {
  let next = 0
  cost = ''
  read = async () => {
    if (Date.now() < next) return
    next = Date.now() + 60_000
    try { cost = (await api('cost')).words } catch { next = 0 }
    draw()
  }
  read()
}
function drawUsage() {
  const agents = Object.entries(data.workers).map(([id, w]) => ({ id, ...w })), found = new Map(makers.map(m => [m, []]))
  // Every limit an agent here draws from, and every other one that was read.
  const add = (id, users, row) => {
    const user = users[0] ?? { id }, key = brand(user.provider ?? '') ?? brand(user.id), hold = data.groups[user.group]?.paused_until
    const maker = user.billing === 'local' || user.kind === 'local_api' ? makers.at(-1) : makers.find(m => m.includes(key)) ?? makers.at(-2)
    if (users.length && users.every(u => u.signed_out)) row.why = 'Signed out. Sign in again on your computer.'
    else if (hold > now()) row.why = 'Paused for another ' + duration(hold - now()) + '.'
    found.get(maker).push({ ...row, id, thread: brand(id) ?? key, picture: row.share === undefined && mark(user.id, 34) })
  }
  for (const [id, w] of Object.entries(data.allowances)) {
    const users = agents.filter(a => a.windows.includes(id))
    if (users.length || w.observed_at) add(id, users, reading(id, w))
  }
  for (const [id, g] of Object.entries(data.groups)) {
    const users = agents.filter(a => a.group === id && !a.windows.length)
    if (users.length) add(id, users, own(id, g, users))
  }
  const list = (title, picture, rows) => rows.length > 0 && h('section', { key: title }, h('h2', picture, title), h('ul.panel.spools', rows.map(r =>
    h('li', { key: r.id, 'data-thread': r.thread }, r.picture || gauge(r.share, r.old), h('div.flow', h('p', h('b', r.name), r.window && ' ' + r.window),
      h('strong.' + (r.share == null ? 'words' : r.old ? 'soft' : r.share <= 10 ? 'warn' : ''), r.value, h('small', r.rest)), r.when && h('small', r.when), r.why && h('small', r.why))))))
  return [h('h1', 'What’s left'),
    [...found].map(([maker, rows]) => list(maker[0], mark(maker[1] ?? '', 20), rows.sort((a, b) => (a.share == null) - (b.share == null) || !!a.old - !!b.old))),
    list('Your computers', icon('laptop', 20), Object.entries(data.computers).sort(([a], [b]) => (b === 'local') - (a === 'local')).map(computer)),
    cost && h('section', { key: 'cost' }, h('h2', 'Last 24 hours'), h('p.soft', cost))]
}

// ---- Leader ----
// The same rules as in the app. Whatever the text says, it only becomes text.
const words = nodes => nodes.map(n => typeof n === 'string' ? n : n.type === 'break' ? h('br') : n.type === 'code' ? h('code', n.text) :
  n.type === 'link' ? link(n) : h(n.type, words(n.children)))
function link({ to, children }) {
  const url = webLink(to)
  if (!url) return words(children)
  // The text can name another address, so the real one stands beside it.
  return h('a', { href: url, target: '_blank', rel: 'noopener noreferrer' }, words(children), plain(children) !== to && h('small', ' ' + new URL(url).host))
}
function block(b) {
  switch (b.type) {
    case 'rule': return h('hr')
    case 'paragraph': return h('p', words(b.text))
    case 'heading': return h('h' + Math.min(6, b.level + 2) + '.head', words(b.text))
    case 'code': return h('pre', { tabindex: 0 }, h('code', b.text))
    case 'quote': return h('blockquote', b.blocks.map(block))
    case 'list': return h(b.start === null ? 'ul' : 'ol', { start: b.start }, b.items.map(({ done, blocks }) => h(done === null ? 'li' : 'li.task',
      done !== null && h('i', { role: 'img', 'aria-label': done ? 'Done' : 'To do' }, done && icon('check', 14)), blocks.map(block))))
    case 'table': {
      const row = (cells, tag) => h('tr', cells.map((c, n) => h(tag, { style: 'text-align:' + (b.align[n] ?? 'left') }, words(c))))
      return h('div.scroll', { role: 'region', 'aria-label': 'Table', tabindex: 0 }, h('table', h('thead', row(b.rows[0], 'th')), h('tbody', b.rows.slice(1).map(r => row(r, 'td')))))
    }
  }
}
/** What the leader offers to do in this turn, or did, as in the app. */
function steps({ id, steps: all }, after) {
  const go = (step, undo, done) => e => act(e, 'step', { turn: id, step, undo }, done, after)
  const how = { done: 'Done.', undone: 'You took this back.', began: 'Nobody knows yet how it ended.' }
  return all?.length > 0 && h('ul.steps', all.map(s => h('li', { key: s.id },
    h('div.flow', h('b', s.says || 'Something it cannot do'), s.text && h('q', s.text), h('small', [s.why, s.state === 'offered' && s.asks, how[s.state]].filter(Boolean).join(' ')),
      s.failed && h('small.bad', 'That did not work: ' + s.failed)),
    s.state === 'offered' ? s.away === false ? h('small', 'Only at your computer.') : h('button', { 'aria-label': 'Do it: ' + s.says, onclick: go(s.n, false, 'Your computer does it') }, 'Do it') :
      s.undo && h('button', { 'aria-label': 'Undo: ' + s.says, onclick: go(s.n, true, 'Taken back') }, 'Undo'))))
}
// The conversation as it was read last, and the message that is on its way.
let talk, sending = '', received, lost = '', earlier
// The page can close before the answer is there. What was sent is no draft any more.
function sent(text) {
  sending = text
  if (text) localStorage.setItem('spool.sent', JSON.stringify([text, earlier]))
  else localStorage.removeItem('spool.sent')
}
function resend() {
  if (sending || !localStorage.getItem('spool.sent')) return
  ;[sending, earlier] = JSON.parse(localStorage.getItem('spool.sent'))
  lost = 'The page closed before it arrived'
}
function leaderView() {
  const log = h('div.chat'), ask = composer('', 'Send', 'Message the leader', 'Message the leader…')
  const inbox = h('div.leader-inbox')
  // These are the inbox's words from the last state reading, not a leader reply.
  // Only the inbox has the question's actual answers and checks.
  function waiting() {
    const entries = data?.inbox.entries ?? [], entry = entries[0]
    const preview = (text, max) => text.length > max ? text.slice(0, max - 1).trimEnd() + '…' : text
    const [picture, name] = entry ? about({ from: entry.from }) : []
    put(inbox, entry && h('section', { 'aria-label': 'Inbox decisions' },
      h('div.leader-inbox-preview', h('p.owner', picture, h('b', name ?? 'Spool'), h('span', (late() > LATE ? 'Last reading. ' : '· ') + 'Inbox · ' + count(entries.length, 'item') + ' waiting')),
        h('p', preview(parts(entry)[0], 72)), entry.why && h('p.soft', preview(entry.why, 60))),
      h('button', { onclick() { show('inbox'); view.focus() } }, 'Open inbox')))
  }
  let newest, hint = 'Reading the conversation…'
  function redraw() {
    const asking = talk?.asking, asked = asking?.message ?? sending
    const turns = talk?.turns.filter(t => t.message && t.id !== asking?.id).reverse() ?? []
    put(log, turns.map(t => [h('p.mine', { key: t.message }, t.message),
      h('div.reply', { key: t.id }, h('p.owner', t.writer && mark(t.writer, 20), h('b', t.status === 'map' ? 'Spool (from the map)' : t.writer ? workerName(t.writer) : 'Leader'), moment(t.at)),
        t.status === 'map' ? h('div.prose', { style: 'white-space:pre-wrap' }, t.answer)
          : t.answer ? h('div.prose', parse(t.answer).map(block)) : h('p.notice', 'No answer. The turn ended as ' + t.status + '.'),
        steps(t, refresh))]),
      asked && [h('p.mine', { key: asked }, asked), h('p.soft.thinking', { key: 'wait' }, asking || !lost ? 'Thinking…' : 'Waiting for your computer…')],
      !asked && !turns.length && h('p.empty', hint))
    // A long answer is read from its start.
    const mine = [...log.querySelectorAll('.mine')].at(-1)
    if (mine !== newest) (newest = mine)?.scrollIntoView()
  }
  async function refresh() {
    try {
      const next = await api('leader')
      // Whoever opened this view anew has another box, and that one takes a message back.
      if (!log.isConnected && tab === 'leader') return
      talk = next
      hint = 'Ask what to run next, what is blocked, or how the fleet is doing.'
      const there = received || [talk.asking, talk.asked, ...talk.turns].some(t => t?.message === sending && !earlier?.includes(t.id))
      // A line can break after the message arrived. Only one that did not comes back.
      if (sending && (there || lost)) {
        if (!there) tell('Not sent. ' + lost, 'bad')
        ask.write([!there && sending, ask.box.value].filter(Boolean).join('\n'))
        sent('')
      }
    } catch (err) { hint = trouble(err) + '.' }
    redraw()
  }
  ask.button.onclick = async () => {
    if (!ask.box.value.trim()) return
    if (sending || talk?.asking) return tell('The leader is still answering', 'bad')
    received = false; lost = ''; earlier = talk?.turns.map(t => t.id)
    sent(ask.box.value)
    ask.write('')
    tell('Thinking…', 'heard')
    redraw()
    try { await api('leader', { message: sending }); received = true } catch (err) { lost = trouble(err) }
    refresh()
  }
  resend()
  view.append(inbox, log); dock.append(ask.node)
  ask.write(ask.box.value)
  redraw()
  paint = waiting
  read = refresh
  refresh()
}

const code = /^#pair=([0-9A-Za-z-]{8,11})$/.exec(location.hash)?.[1]
history.replaceState(null, '', '/')
if (code) device = null
if (device) start()
else pairing(code?.replace(/^(.{4})(.{4})$/, '$1-$2'))
