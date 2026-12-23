// The phone's view of one factory. Everything shown comes from the engine and
// is placed as text, never as HTML.
import { parse, plain, webLink } from './markdown.mjs'

const KEY = 'spool.device'
const app = document.getElementById('app')
const SVG = 'http://www.w3.org/2000/svg'

function fill(node, props, kids) {
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value == null || value === false) continue
    if (key.startsWith('on')) node.addEventListener(key.slice(2), value)
    else if (key === 'style') for (const [k, v] of Object.entries(value)) node.style.setProperty(k, v)
    else node.setAttribute(key, value === true ? '' : value)
  }
  node.append(...kids.flat(3).filter(k => k || k === 0))
  return node
}
const h = (tag, props, ...kids) => fill(document.createElement(tag), props, kids)
const s = (tag, props, ...kids) => fill(document.createElementNS(SVG, tag), props, kids)
function put(node, ...kids) {
  node.replaceChildren()
  fill(node, null, kids)
}

const paths = {
  now: ['M22 12h-4l-3 9L9 3l-3 9H2'],
  jobs: ['M3 6l1.5 1.5L7 5', 'M3 13l1.5 1.5L7 12', 'M11 6h10', 'M11 13h10', 'M11 20h10', 'M4 20h1'],
  usage: ['M12 14l4-4', 'M3.3 19a10 10 0 1 1 17.4 0'],
  leader: ['M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z'],
  close: ['M18 6L6 18', 'M6 6l12 12'],
  send: ['M12 19V5', 'M5 12l7-7 7 7'],
  play: ['M7 4l13 8-13 8z'],
  pause: ['M8 5v14', 'M16 5v14'],
  stop: ['M6 6h12v12H6z'],
  check: ['M20 6L9 17l-5-5'],
  cross: ['M18 6L6 18', 'M6 6l12 12'],
  move: ['M5 12h14', 'M13 6l6 6-6 6'],
  note: ['M21 12a8 8 0 0 1-11.5 7.2L4 21l1.8-5.5A8 8 0 1 1 21 12z'],
  cup: ['M4 9h13v6a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5z', 'M17 11h1.5a2.5 2.5 0 0 1 0 5H17', 'M8 3v2.5', 'M12.5 3v2.5'],
  laptop: ['M6 5h12a1 1 0 0 1 1 1v10H5V6a1 1 0 0 1 1-1z', 'M2.5 19.5h19'],
  chip: ['M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z', 'M9.5 9.5h5v5h-5z', 'M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3'],
}
const icon = (name, size = 20) => s('svg', { viewBox: '0 0 24 24', width: size, height: size, class: 'icon', 'aria-hidden': 'true' }, paths[name].map(d => s('path', { d })))

const names = {
  codex: 'Codex', claude: 'Claude', opus: 'Claude Opus', sonnet: 'Claude Sonnet', haiku: 'Claude Haiku', fable: 'Claude Fable',
  agy: 'Antigravity', gemini: 'Gemini', grok: 'Grok', glm: 'GLM', openai: 'OpenAI', anthropic: 'Anthropic', xai: 'xAI', devin: 'Devin',
  cursor: 'Cursor', qwen: 'Qwen', local: 'Local model', ollama: 'Ollama', search: 'Search worker',
}
const windows = { short: 'short window', week: 'weekly', day: 'daily', grant: 'credits' }
const pretty = id => id.replace(/[_-]/g, ' ').replace(/^./, c => c.toUpperCase())
function workerName(id) {
  const words = id.split('-'), of = (kind, own) => own.join('') && names[kind] && names[kind] + ', ' + pretty(own.join('-'))
  return names[id] ?? (of(words[0], words.slice(1)) || of(words[words.length - 1], words.slice(0, -1)) || pretty(id))
}
const jobName = id => id.startsWith('find-') ? 'Repair ' + id.slice(5, 13) : id.replace(/([a-f0-9]{8})[a-f0-9]{25,}/g, '$1…')
function brand(id) {
  const base = id.split('-')[0]
  if (id.includes('qwen')) return 'qwen'
  return { opus: 'claude', fable: 'claude', duet: 'claude', claude: 'claude', codex: 'codex', agy: 'antigravity', antigravity: 'antigravity', google: 'gemini', gemini: 'gemini',
    grok: 'grok', xai: 'xai', devin: 'devin', ollama: 'ollama', openai: 'openai', anthropic: 'anthropic', glm: 'zai', zai: 'zai' }[base]
}
const mark = (id, size = 22) => brand(id) ? h('img', { src: '/brands/' + brand(id) + '.svg', width: size, height: size, alt: '', class: 'mark ' + brand(id) }) : icon('chip', size)
function meter(id) {
  const parts = id.split('-'), last = parts.at(-1)
  const owner = { google: 'Google', duet: 'Claude Duet', local: 'Local models' }[parts[0]] ?? names[parts[0]] ?? pretty(parts[0])
  return { name: parts.length > 2 ? owner + ' ' + pretty(parts.slice(1, -1).join(' ')) : owner, window: parts.length > 1 ? windows[last] ?? pretty(last).toLowerCase() : '' }
}

const seconds = () => Date.now() / 1000
function duration(total) {
  const n = Math.max(0, Math.floor(total))
  return n >= 86400 ? Math.floor(n / 86400) + 'd ' + Math.floor(n % 86400 / 3600) + 'h' : n >= 3600 ? Math.floor(n / 3600) + 'h ' + Math.floor(n % 3600 / 60) + 'm' : n >= 60 ? Math.floor(n / 60) + 'm' : n + 's'
}
// Drawn once a minute, so it never counts seconds.
const ago = at => now() - at < 60 ? 'just now' : duration(now() - at) + ' ago'
const clock = n => Math.floor(n / 60) + ':' + String(Math.floor(n % 60)).padStart(2, '0')
const count = (n, one, many = one + 's') => n + ' ' + (n === 1 ? one : many)
const time = at => new Date(at * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })

let device = localStorage.getItem(KEY)
let data = null, tab = 'now', offline = false, skew = 0

class Refused extends Error {}
const trouble = err => err instanceof Refused ? err.message : 'Can’t reach your computer'
async function api(path, body) {
  const response = await fetch('/api/' + path, {
    method: body ? 'POST' : 'GET', cache: 'no-store',
    headers: { ...(device && { authorization: 'Bearer ' + device }), ...(body && { 'content-type': 'application/json' }) },
    body: body && JSON.stringify(body),
  })
  const result = await response.json().catch(() => ({ error: 'Unexpected reply' }))
  if (response.status === 401 && device) { forget('This phone is no longer paired.'); throw new Refused('Pair this phone again') }
  if (!response.ok) throw new Refused(result.error ?? 'Something went wrong')
  return result
}
function forget(message) {
  device = null; data = null
  localStorage.removeItem(KEY)
  document.querySelectorAll('dialog').forEach(d => d.remove())
  pairing('', message)
}

let toastTimer
function toast(text, bad = false) {
  document.querySelector('.toast')?.remove()
  const box = h('div', { class: 'toast' + (bad ? ' bad' : ''), role: bad ? 'alert' : 'status' }, text)
  ;(document.querySelector('dialog[open]') ?? document.body).append(box)
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => box.remove(), 4200)
}
/** Run an action once, whatever the tapping, and report how it went. */
async function act(button, path, body, done) {
  if (button.disabled) return false
  button.disabled = true
  try {
    const result = await api(path, body)
    if (done) toast(done)
    await poll()
    return result
  } catch (err) {
    toast(trouble(err), true)
    return false
  } finally { button.disabled = false }
}

function pairing(code = '', message = '') {
  const input = h('input', { id: 'code', value: code, autocomplete: 'one-time-code', autocapitalize: 'characters', autocorrect: 'off', spellcheck: 'false', maxlength: 11, placeholder: 'XXXX-XXXX', required: true })
  const guess = /iPhone/.test(navigator.userAgent) ? 'iPhone' : /iPad/.test(navigator.userAgent) ? 'iPad' : /Android/.test(navigator.userAgent) ? 'Android phone' : 'Phone'
  const name = h('input', { id: 'name', value: guess, maxlength: 40, required: true })
  const error = h('p', { class: 'error', role: 'alert' }, message)
  const button = h('button', { class: 'primary wide' }, 'Pair this phone')
  app.replaceChildren(h('main', { class: 'pair' },
    h('img', { src: '/spool.svg', width: 64, height: 64, alt: '' }),
    h('h1', null, 'Pair with Spool'),
    h('p', null, 'On your computer, open Phone access in Spool or run ', h('code', null, 'spool remote pair'), '. Then scan the code or type it here.'),
    h('form', {
      async onsubmit(event) {
        event.preventDefault()
        button.disabled = true; error.textContent = ''
        try {
          const joined = await api('pair', { code: input.value, name: name.value })
          device = joined.token
          localStorage.setItem(KEY, device)
          start()
        } catch (err) {
          error.textContent = trouble(err)
          button.disabled = false
        }
      },
    }, h('label', { for: 'code' }, 'Code'), input, h('label', { for: 'name' }, 'Name for this phone'), name, error, button)))
}

// ---- Shell ----
const tabs = [['now', 'Now'], ['jobs', 'Jobs'], ['usage', 'Usage'], ['leader', 'Leader']]
let view, bar, head
function start() {
  head = h('header'); view = h('main'); bar = h('nav', { 'aria-label': 'Views' })
  app.replaceChildren(head, view, bar)
  shown = {}
  show(tab)
  void poll()
}
function show(next) {
  tab = next === 'leader' && !data?.can.leader ? 'now' : next
  bar.replaceChildren(...tabs.filter(([id]) => id !== 'leader' || data?.can.leader).map(([id, label]) =>
    h('button', { 'aria-current': id === tab ? 'page' : null, onclick() { if (tab !== id) { show(id); scrollTo(0, 0) } } }, icon(id, 22), label)))
  shown = {}
  view.className = tab
  view.replaceChildren()
  if (tab === 'leader') leaderView()
  draw()
}

// Rebuild a section only when what it shows has changed, so taps, focus and
// scrolling survive every refresh.
let shown = {}
function section(name, basis, build) {
  const key = JSON.stringify(basis)
  if (shown[name]?.key === key) return
  const next = build() || h('div', { hidden: true })
  if (shown[name]) shown[name].node.replaceWith(next)
  else view.append(next)
  shown[name] = { key, node: next }
}

// Every look plans the next one, so a shift started here is followed at once.
let timer
async function poll() {
  if (!document.hidden) await look()
  clearTimeout(timer)
  if (device) timer = setTimeout(poll, document.hidden ? 20_000 : data?.queue.consumer_active ? 2000 : 5000)
}
document.addEventListener('visibilitychange', () => { if (!document.hidden && device) poll() })
async function look() {
  try {
    const next = await api('state')
    const first = !data, leader = data?.can.leader
    data = next; offline = false
    // Elapsed times follow the computer's clock, which may differ from this one.
    skew = next.as_of - seconds()
    if (first || leader !== next.can.leader) show(tab)
    else draw()
  } catch (err) {
    if (err instanceof Refused && !device) return
    offline = trouble(err)
    draw()
  }
}
// While the computer is away, time stands still at what it said last.
const now = () => offline && data ? data.as_of : seconds() + skew
setInterval(() => {
  for (const el of document.querySelectorAll('[data-since]')) el.textContent = clock(Math.max(0, now() - el.dataset.since))
}, 1000)

const calls = () => data.runs.flatMap(run => run.calls.map(call => ({ run, call })))
const open = () => calls().filter(({ call }) => call.outcome === 'working')
function state() {
  const q = data.queue
  return q.stopping ? ['Stopping', 'warn'] : q.paused ? ['Paused', 'warn'] : q.consumer_active ? [open().length ? 'Working' : 'Listening', 'live'] : ['Idle', '']
}

function draw() {
  if (!head) return
  const [label, tone] = data ? state() : ['Connecting', '']
  put(head, h('img', { src: '/spool.svg', width: 28, height: 28, alt: 'Spool' }), h('strong', null, data?.name ?? 'Spool'),
    h('span', { class: 'state ' + (offline ? 'bad' : tone) }, h('i'), offline ? 'Offline' : label),
    data && offline && h('p', { class: 'notice' }, offline + '. What you see is ' + duration(seconds() + skew - data.as_of) + ' old.'))
  app.classList.toggle('offline', !!offline)
  if (!data) { put(view, h('p', { class: 'empty' }, offline ? offline + '. Trying again.' : 'Reading your fleet…')); shown = {}; return }
  if (view.firstChild?.className === 'empty' && !Object.keys(shown).length) view.replaceChildren()
  ;({ now: drawNow, jobs: drawJobs, usage: drawUsage, leader: () => {} })[tab]()
}

// ---- Now ----
function drawNow() {
  const q = data.queue, live = open()
  const waiting = waits.reduce((n, state) => n + (q.counts[state] ?? 0), 0)
  section('hero', [live.length, q, data.can.start], () => {
    const title = live.length ? count(live.length, 'agent') + ' working' : q.consumer_active ? 'Listening for work' : q.paused ? 'Paused' : 'Nothing running'
    const done = q.counts.verified ?? 0
    const facts = [done && count(done, 'verified change'), waiting && waiting + ' waiting'].filter(Boolean).join(', ') || (live.length || data.jobs.length ? 'No verified changes yet' : 'Add a job from your computer to begin')
    return h('section', { class: 'hero' }, h('h1', null, title), h('p', null, facts), controls())
  })
  section('elsewhere', data.elsewhere, () => data.elsewhere && h('p', { class: 'soft' }, data.elsewhere + ' Open it in Spool on your computer.'))
  const disks = Object.values(q.storage ?? {}).map(hold => hold.words)
  section('storage', disks, () => disks.length > 0 && h('p', { class: 'notice' }, disks.join(' ')))
  section('live', live.map(({ run, call }) => [run.run, call.worker, call.step, call.role]), () => live.length > 0 && h('section', { class: 'cards', 'aria-label': 'Working now' }, live.map(({ run, call }) =>
    h('article', null, mark(call.worker, 32),
      h('div', null, h('b', null, workerName(call.worker)), h('p', null, call.role === 'reader' ? 'Reviewing ' : 'Writing ', run.job ? jobName(run.job) : 'a leader reply')),
      h('time', { 'data-since': call.start }, clock(Math.max(0, now() - call.start))),
      run.job && h('button', { onclick: () => job(run.job) }, icon('note', 16), 'Steer')))))
  section('improve', [data.improve, Math.floor(now() / 60)], shipping)
  section('hour', [data.runs, Math.floor(now() / 15)], lanes)
  section('awake', q.awake, () => {
    if (!q.awake) return null
    const all = [q.awake.here, ...Object.values(q.awake.hosts)], held = all.filter(x => x === 'held').length
    const trouble = all.filter(x => !['held', 'starting', 'allowed'].includes(x)).length
    return held > 0 && h('p', { class: 'awake' }, icon('cup', 17), 'Keeping ' + count(held, 'computer') + ' awake' + (trouble ? '. ' + trouble + ' may sleep' : ''))
  })
  section('story', data.runs, story)
}
function controls() {
  const q = data.queue
  if (q.stopping) return h('p', { class: 'soft' }, 'Finishing the current step, then stopping.')
  const button = (name, label, action, done, kind = '') => h('button', { class: kind, onclick: e => act(e.currentTarget, 'queue', { action }, done) }, icon(name, 18), label)
  if (q.consumer_active) return h('div', { class: 'row' },
    q.paused ? button('play', 'Resume', 'resume', 'Taking new work again', 'primary') : button('pause', 'Pause', 'pause', 'No new work will start'),
    button('stop', 'Stop', 'checkpoint', 'Stopping after the current step'))
  if (q.paused) return h('div', { class: 'row' }, button('play', 'Resume', 'resume', 'The queue is open again', 'primary'))
  if (!data.can.start) return h('p', { class: 'soft' }, 'Start work from your computer.')
  return h('div', { class: 'row' }, h('button', { class: 'primary', onclick: shift }, icon('play', 18), 'Start work'))
}
function shift() {
  const max = data.can.start.max_hours
  const choices = [[0, 'Until the queue is empty'], ...[1, 4, 8, 12, 24].filter(n => n <= max).map(n => [n, 'For ' + count(n, 'hour')])]
  sheet('Start work', close => [
    h('p', { class: 'soft' }, 'Agents use the workers and spending limits already set on your computer.'),
    h('div', { class: 'choices' }, choices.map(([hours, label]) => h('button', {
      async onclick(e) { if (await act(e.currentTarget, 'start', { hours }, 'Work started')) close() },
    }, label)))])
}

/** What the improvement loop released last and what waits, once it ships by itself. */
function shipping() {
  const loop = data.improve
  if (!loop) return null
  const { last, waits, paused } = loop, url = webLink(loop.url ?? '')
  const news = (title, note, all) => h('div', null, h('h3', null, title, h('span', null, note)),
    h('ul', null, all.slice(0, 3).map(text => h('li', null, text))), all.length > 3 && h('p', null, 'And ' + (all.length - 3) + ' more'))
  const problem = loop.stage === 'failing' ? 'A check failed on GitHub. ' + (paused ? 'The fix waits until you continue.' : 'The next change has to fix it.') :
    loop.stage === 'closed' ? 'The pull request was closed. The next change opens a new one.' :
    loop.trouble && (loop.releasing ? 'The release' : 'The last step') + ' failed. Run spool improve status on your computer to see why.'
  const doing = !loop.running ? 'The loop is not running. Start it on your computer.' : paused ? 'Paused. What was accepted still goes out.' :
    loop.releasing ? 'The release is running.' : loop.stage === 'checking' ? 'Checks are running on GitHub.' : !waits.length && 'Nothing waits to go out.'
  return h('section', null, h('h2', null, 'Improving'), h('div', { class: 'panel ship' },
    last && news(last.released ? 'Released last' : 'Merged last', ago(last.at), last.titles),
    waits.length > 0 && news('Waiting', waits.length, waits),
    h('div', null, problem && h('p', { class: 'warn' }, problem), doing && h('p', null, doing),
      url && ['checking', 'failing'].includes(loop.stage) && h('a', { href: url, target: '_blank', rel: 'noopener noreferrer' }, 'Pull request ' + loop.number),
      h('button', { class: 'wide', onclick: e => act(e.currentTarget, 'improve', { paused: !paused }, paused ? 'Improving again' : 'Improving is paused') },
        icon(paused ? 'play' : 'pause', 18), paused ? 'Continue improving' : 'Pause improving'))))
}

function outcome(run, call) {
  if (['working', 'lost'].includes(call.outcome)) return call.outcome
  if (call.outcome !== 'replied') return 'stopped'
  return (call.role === 'writer' && run.marks.find(m => m.step === call.step && ['passed', 'failed'].includes(m.kind))?.kind) || 'replied'
}
const legend = { working: 'Working', passed: 'Passed', failed: 'Failed', replied: 'Replied', stopped: 'Stopped', lost: 'Lost' }
function lanes() {
  const all = calls()
  if (!all.length) return null
  const end = now(), span = 3600, by = new Map()
  for (const item of all) by.set(item.call.worker, [...by.get(item.call.worker) ?? [], item])
  const used = new Set(all.map(({ run, call }) => outcome(run, call)))
  return h('section', null, h('h2', null, 'Last hour'), h('div', { class: 'panel lanes' },
    [...by].map(([worker, items]) => h('div', { class: 'lane' }, mark(worker, 20), h('small', null, workerName(worker)),
      h('div', { role: 'img', 'aria-label': count(items.length, 'call') }, items.map(({ run, call }) => {
        const from = Math.max(0, (call.start - (end - span)) / span * 100), to = call.end == null ? 100 : Math.min(100, (call.end - (end - span)) / span * 100)
        return h('i', { class: outcome(run, call), style: { left: Math.min(from, 98.5) + '%', width: Math.max(1.5, to - from) + '%' } })
      })))),
    h('div', { class: 'scale' }, h('span', null, time(end - span)), h('span', null, 'Now')),
    h('div', { class: 'legend' }, Object.keys(legend).filter(k => used.has(k)).map(k => h('span', null, h('i', { class: k }), legend[k])))))
}
function story() {
  const lines = []
  for (const run of data.runs) if (run.job) for (const m of run.marks) {
    const job = h('b', null, jobName(run.job))
    lines.push([m.at, run.job, ...(m.kind === 'passed' ? ['check', 'good', [job, ' passed its checks']] : m.kind === 'failed' ? ['cross', 'warn', [job, ' failed its checks']] :
      m.kind === 'handoff' ? ['move', '', [job, ' moved to ' + workerName(m.worker ?? '')]] : ['pause', '', [job, ' paused']])])
  }
  lines.sort((a, b) => b[0] - a[0])
  return lines.length > 0 && h('section', null, h('h2', null, 'What happened'), h('ol', { class: 'panel story' }, lines.slice(0, 12).map(([at, id, name, tone, text]) =>
    h('li', null, h('button', { onclick: () => job(id) }, h('i', { class: tone }, icon(name, 14)), h('span', null, text), h('time', null, time(at)))))))
}

// ---- Jobs ----
const waits = ['queued', 'blocked', 'paused', 'uncertain', 'interrupted']
const groups = [['Needs you', ['held']], ['Working', ['running']], ['Waiting', waits], ['Finished', null]]
const tones = { verified: 'good', failed: 'bad', abandoned: 'bad', running: 'live', queued: 'live', held: 'warn', uncertain: 'warn', interrupted: 'warn', blocked: 'warn', paused: 'warn' }
function drawJobs() {
  section('jobs', [data.jobs, Math.floor(now() / 60)], () => {
    if (!data.jobs.length) return h('p', { class: 'empty' }, 'No jobs yet. Add one from your computer.')
    const named = groups.flatMap(g => g[1] ?? [])
    return h('div', null, groups.map(([title, states]) => {
      const rows = data.jobs.filter(j => states ? states.includes(j.status) : !named.includes(j.status))
      return rows.length > 0 && h('section', null, h('h2', null, title, h('span', null, rows.length)), h('ol', { class: 'panel jobs' }, rows.map(j => {
        const who = j.calling?.workers[0] ?? j.writer
        return h('li', null, h('button', { onclick: () => job(j.id) }, who ? mark(who, 24) : h('span', { class: 'nobody' }),
          h('span', null, h('b', null, jobName(j.id)), h('small', { class: tones[j.status] ?? '' }, pretty(j.status) + (j.notes ? ', ' + count(j.notes, 'note') : ''))), h('time', null, pretty(ago(j.updated_at)))))
      })))
    }))
  })
}
function sheet(title, build) {
  const dialog = h('dialog', { 'aria-label': title, onclick: e => { if (e.target === dialog) close() }, onclose: () => dialog.remove() })
  const close = () => dialog.close()
  dialog.append(h('div', { class: 'sheet' }, h('div', { class: 'sheetHead' }, h('h2', null, title), h('button', { class: 'round', 'aria-label': 'Close', onclick: close }, icon('close'))), build(close)))
  document.body.append(dialog)
  dialog.showModal()
  return close
}
/** A box that grows with what is typed into it, and the button that sends it. */
function composer(name, label, hint) {
  const button = h('button', { class: 'round send', 'aria-label': name }, icon('send'))
  const box = h('textarea', { rows: 1, placeholder: hint, 'aria-label': label, oninput: () => write(box.value) })
  function write(text) {
    if (box.value !== text) box.value = text
    button.disabled = !text.trim()
    // Safari only learned `field-sizing` in version 26.
    box.style.height = 'auto'
    box.style.height = box.scrollHeight ? box.scrollHeight + 'px' : ''
  }
  write('')
  return { box, button, write, node: h('div', { class: 'compose' }, box, button) }
}
const noteState = { waiting: 'Waiting for the next agent call', sent: 'Sent', too_large: 'Too large for this agent', unread: 'The job ended before any agent read it' }
function job(id) {
  const about = h('div', { class: 'job' }, h('p', { class: 'soft' }, 'Reading this job…')), more = h('div', { class: 'job' })
  const note = composer('Send note', 'Note to this job’s agents', 'Tell the agents something…')
  note.node.hidden = true
  const close = sheet(jobName(id), () => h('div', { class: 'job' }, about, note.node, more))
  let last
  async function refresh() {
    let found
    try { found = await api('jobs/' + encodeURIComponent(id)) } catch (err) {
      if (!last) put(about, h('p', { class: 'soft' }, trouble(err)))
      return
    }
    const row = data?.jobs.find(j => j.id === id)
    const key = JSON.stringify([found, row])
    if (key === last) return
    last = key
    const { notes } = found
    const leftOff = { interrupted: 'The queue stopped in the middle', uncertain: 'An agent call broke off' + (row?.pending ? ', and the agent may still work' : '') }[row?.status]
    // The box stays where it is, so a refresh never interrupts typing.
    note.node.hidden = !notes.open || !notes.remaining
    put(about,
      row && h('p', { class: 'status ' + (tones[row.status] ?? '') }, h('i'), pretty(row.status), row.calling && ', ' + workerName(row.calling.workers[0]) + ' is on it'),
      leftOff && h('p', { class: 'soft' }, leftOff + (data.queue.consumer_active ? '. The queue goes on' : '. Start work to go on') + ' with this job' + (row.until > now() ? ' in ' + duration(row.until - now()) + ' at the latest.' : '.')),
      h('p', { class: 'goal' }, found.goal),
      h('p', { class: 'soft' }, count(found.files, 'file') + ' in scope'),
      notes.notes.length > 0 && h('ul', { class: 'notes' }, notes.notes.map(n => h('li', null, h('p', null, n.text),
        h('small', null, n.state === 'sent' ? 'Read by ' + [...new Set(n.recipients.map(r => workerName(r.worker)))].join(', ') : noteState[n.state])))))
    put(more,
      notes.open && h('p', { class: 'soft' }, 'Agents see a note at their next call, not in the middle of one.'),
      row?.status === 'held' && !row.pending && h('button', { class: 'wide', onclick: e => act(e.currentTarget, 'queue', { action: 'retry', id }, 'Back in the queue').then(ok => ok && close()) }, 'Try again'),
      row && !row.pending && [...waits, 'held'].includes(row.status) && h('button', { class: 'wide danger', onclick(e) {
        const b = e.currentTarget
        if (b.dataset.sure) return act(b, 'queue', { action: 'cancel', id }, 'Job canceled').then(ok => ok && close())
        b.dataset.sure = 'yes'; b.textContent = 'Tap again to cancel this job'
      } }, 'Cancel job'))
  }
  note.button.onclick = async () => {
    const saved = await act(note.button, 'note', { id, text: note.box.value }, 'Note saved for the next agent call')
    note.write(saved ? '' : note.box.value)
    void refresh()
  }
  void refresh()
  const every = setInterval(() => about.isConnected ? refresh() : clearInterval(every), 3000)
}

// ---- Usage ----
function left(w) {
  const at = now()
  if (w.failed || w.expired || [w.valid_until, w.reset_at, w.expires_at].some(t => t != null && t <= at)) return null
  if (w.observed_remaining_bps != null) return w.observed_remaining_bps / 100
  return w.kind !== 'observed' && w.used != null && w.limit > 0 ? Math.max(0, 100 - w.used * 100 / w.limit) : null
}
// Thread thickness is the reading, as in the app. An older one is pale, and a
// missing one shows a bare, dashed core instead of an empty spool.
function gauge(share, old) {
  const half = share ? 7.5 + share / 100 * 15.5 : 0
  return s('svg', { viewBox: '0 0 60 66', class: 'gauge' + (share == null ? ' unread' : old ? ' old' : ''), 'aria-hidden': 'true' },
    s('rect', { class: 'core', x: 24, y: 9, width: 12, height: 48 }),
    half > 0 && s('g', { class: 'thread' }, Array.from({ length: 7 }, (_, i) => s('rect', { x: 30 - half, width: half * 2, y: 12.4 + i * 6.1, height: 5, rx: 2.5, transform: `rotate(-5 30 ${14.9 + i * 6.1})` }))),
    s('rect', { class: 'flange', x: 3, y: 2, width: 54, height: 7.5, rx: 3.75 }), s('rect', { class: 'flange', x: 3, y: 56.5, width: 54, height: 7.5, rx: 3.75 }))
}
// The app's order, each maker with the marks that belong to it.
const makers = [['Anthropic', 'anthropic', 'claude'], ['OpenAI', 'openai', 'codex'], ['Google', 'gemini', 'antigravity'], ['xAI', 'xai', 'grok'], ['Cognition', 'devin'], ['Z.ai', 'zai'], ['Other providers'], ['Local models']]
const number = n => n.toLocaleString([], { maximumFractionDigits: 1 })
const size = n => n >= 2 ** 40 ? number(n / 2 ** 40) + ' TiB' : number(n / 2 ** 30) + ' GiB'
const percent = n => (n < 10 ? number(n) : Math.round(n)) + '%'

/** One limit of a plan: the last reading, how old it is and why there is no newer one. */
function reading(id, w) {
  const at = now(), fresh = left(w), end = w.reset_at ?? w.expires_at, known = w.observed_remaining_bps
  const over = w.expires_at != null && w.expires_at <= at
  const share = fresh ?? (known == null || over ? null : known / 100)
  return {
    ...meter(id), share, old: fresh == null,
    value: over ? 'Ended' : share == null ? 'No reading yet' : percent(share), rest: share != null && ' left',
    when: over ? ago(w.expires_at) : fresh == null ? w.observed_at && 'Read ' + ago(w.observed_at) : end == null ? 'No reset date' : (w.reset_at ? 'Resets in ' : 'Ends in ') + duration(end - at),
    why: fresh != null || over ? '' : w.error === 'disabled by provider' ? 'Another limit of this plan is used up. This one waits for its reset.' :
      w.error === 'collector unavailable' ? 'The last check failed.' :
      w.error && !/^(missing|stale) /.test(w.error) ? pretty(w.error) + '.' :
      share != null ? end <= at && 'It has reset since.' :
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
    when: !none && 'Spool’s own limit' + (g.expires_at ? ', ends in ' + duration(g.expires_at - now()) : ''),
    why: users[0].billing !== 'local' && 'Nothing reads the plan itself yet.',
  }
}
function computer([id, c]) {
  const agents = Object.values(data.workers).filter(w => (w.peer ?? 'local') === id).length
  return {
    picture: icon('laptop', 34), name: id === 'local' ? 'Main computer' : id, value: count(agents, 'agent'),
    when: [c.cpu_busy_bps != null && 'CPU ' + percent(c.cpu_busy_bps / 100), c.ram_available_bytes != null && size(c.ram_available_bytes) + ' memory free',
      c.disk_free_bytes != null && size(c.disk_free_bytes) + ' disk free'].filter(Boolean).join(', '),
    why: [c.failed && 'The last check failed.', c.observed_at ? 'Read ' + ago(c.observed_at) + '.' : !c.failed && 'Not checked yet. Open Compute on your computer to look.'].filter(Boolean).join(' '),
  }
}
function drawUsage() {
  section('usage', [data.allowances, data.groups, data.workers, data.computers, Math.floor(now() / 60)], () => {
    const agents = Object.entries(data.workers).map(([id, w]) => ({ id, ...w })), found = new Map(makers.map(m => [m, []]))
    // Every limit an agent here draws from, and every other one that was read.
    const add = (id, users, row) => {
      const [user] = users, key = brand(user?.provider ?? '') ?? brand(user?.id ?? id), hold = data.groups[user?.group]?.paused_until
      const maker = user?.billing === 'local' || user?.kind === 'local_api' ? makers.at(-1) : makers.find(m => key && m.includes(key)) ?? makers.at(-2)
      if (users.length && users.every(u => u.signed_out)) row.why = 'Signed out. Sign in again on your computer.'
      else if (hold > now()) row.why = 'Paused for another ' + duration(hold - now()) + '.'
      found.get(maker).push({ ...row, thread: brand(id) ?? key, picture: row.share === undefined && mark(user.id, 34) })
    }
    for (const [id, w] of Object.entries(data.allowances)) {
      const users = agents.filter(a => a.windows.includes(id))
      if (users.length || w.observed_at) add(id, users, reading(id, w))
    }
    for (const [id, g] of Object.entries(data.groups)) {
      const users = agents.filter(a => a.group === id && !a.windows.length)
      if (users.length) add(id, users, own(id, g, users))
    }
    const list = (title, picture, rows) => rows.length > 0 && h('section', null, h('h2', null, picture, title), h('ul', { class: 'panel spools' }, rows.map(r =>
      h('li', { 'data-thread': r.thread ?? '' }, r.picture || gauge(r.share, r.old), h('p', null, h('b', null, r.name), r.window && ' ' + r.window),
        h('strong', { class: r.share == null ? 'words' : r.old ? 'soft' : r.share <= 10 ? 'warn' : null }, r.value, h('small', null, r.rest)), r.when && h('small', null, r.when), r.why && h('small', null, r.why)))))
    return h('div', null, h('h1', null, 'What’s left'),
      [...found].map(([maker, rows]) => list(maker[0], maker[1] ? mark(maker[1], 20) : icon('chip', 20), rows.sort((a, b) => (a.share == null) - (b.share == null) || !!a.old - !!b.old))),
      list('Your computers', icon('laptop', 20), Object.entries(data.computers).sort(([a], [b]) => (b === 'local') - (a === 'local')).map(computer)))
  })
}

// ---- Leader ----
// The same rules as in the app. Whatever the text says, it only becomes text.
const words = nodes => nodes.map(n => typeof n === 'string' ? n : n.type === 'break' ? h('br') : n.type === 'code' ? h('code', null, n.text) :
  n.type === 'link' ? link(n) : h(n.type, null, words(n.children)))
function link({ to, children }) {
  const url = webLink(to)
  if (!url) return h('span', null, words(children))
  // The text can name another address, so the real one stands beside it.
  return h('a', { href: url, target: '_blank', rel: 'noopener noreferrer' }, words(children), plain(children) !== to && h('small', null, ' ' + new URL(url).host))
}
function block(b) {
  switch (b.type) {
    case 'rule': return h('hr')
    case 'paragraph': return h('p', null, words(b.text))
    case 'heading': return h('h' + Math.min(6, b.level + 2), null, words(b.text))
    case 'code': return h('pre', { tabindex: 0 }, h('code', null, b.text))
    case 'quote': return h('blockquote', null, b.blocks.map(block))
    case 'list': return h(b.start === null ? 'ul' : 'ol', { start: b.start }, b.items.map(({ done, blocks }) => h('li', { class: done === null ? null : 'task' },
      done !== null && h('i', { role: 'img', 'aria-label': done ? 'Done' : 'To do' }, done && icon('check', 14)), blocks.map(block))))
    case 'table': {
      const row = (cells, tag) => h('tr', null, cells.map((c, n) => h(tag, { style: { 'text-align': b.align[n] ?? 'left' } }, words(c))))
      return h('div', { class: 'scroll', role: 'region', 'aria-label': 'Table', tabindex: 0 }, h('table', null, h('thead', null, row(b.rows[0], 'th')), h('tbody', null, b.rows.slice(1).map(r => row(r, 'td')))))
    }
  }
}
function leaderView() {
  const log = h('div', { class: 'chat', 'aria-live': 'polite' }, h('p', { class: 'empty' }, 'Reading the conversation…'))
  const ask = composer('Send', 'Message the leader', 'Message the leader…')
  let sending = '', last
  async function refresh() {
    let report = { turns: [] }, problem = ''
    try { report = await api('leader') } catch (err) {
      // What was read before stays. The header says that the computer is away.
      if (log.querySelector('.mine')) return
      problem = trouble(err) + '.'
    }
    const asking = report.asking?.message ?? sending
    const key = JSON.stringify([report.turns, asking, problem])
    if (key === last) return
    last = key
    const turns = [...report.turns].reverse().filter(t => t.message && t.id !== report.asking?.id)
    put(log, turns.map(t => [h('p', { class: 'mine' }, t.message), h('div', { class: 'reply' }, h('p', { class: 'owner' }, t.writer && mark(t.writer, 20), h('b', null, t.writer ? workerName(t.writer) : 'Leader'), time(t.at)),
      t.answer ? h('div', { class: 'prose' }, parse(t.answer).map(block)) : h('p', { class: 'notice' }, 'No answer. The turn ended as ' + t.status + '.'))]),
      asking && [h('p', { class: 'mine' }, asking), h('p', { class: 'soft thinking', role: 'status' }, 'Thinking…')])
    if (!log.childNodes.length) put(log, h('p', { class: 'empty' }, problem || 'Ask what to run next, what is blocked, or how the fleet is doing.'))
    // A long answer is read from its start.
    ;[...log.querySelectorAll('.mine')].at(-1)?.scrollIntoView()
  }
  ask.button.onclick = async () => {
    sending = ask.box.value
    const reply = act(ask.button, 'leader', { message: sending })
    ask.write('')
    void refresh()
    const ok = await reply
    ask.write(ok ? ask.box.value : ask.box.value || sending)
    sending = ''
    void refresh()
  }
  put(view, log, h('div', { class: 'dock' }, ask.node))
  void refresh()
  const every = setInterval(() => log.isConnected ? document.hidden || refresh() : clearInterval(every), 2500)
}

const code = /^#pair=([0-9A-Za-z-]{8,11})$/.exec(location.hash)?.[1]
if (location.hash) history.replaceState(null, '', '/')
if (code) { device = null; pairing(code.length === 8 ? code.slice(0, 4) + '-' + code.slice(4) : code) }
else if (device) start()
else pairing()
