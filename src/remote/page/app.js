// The phone's view of one factory. Everything shown comes from the engine and
// is placed as text, never as HTML.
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
  node.append(...kids.flat(3).filter(k => k != null && k !== false))
  return node
}
const h = (tag, props, ...kids) => fill(document.createElement(tag), props, kids)
const s = (tag, props, ...kids) => fill(document.createElementNS(SVG, tag), props, kids)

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
  cup: ['M4 9h13v6a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5z', 'M17 11h1.5a2.5 2.5 0 0 1 0 5H17', 'M8 3v2.5', 'M12.500 3v2.5'],
  chip: ['M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z', 'M9.500 9.500h5v5h-5z', 'M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3'],
}
const icon = (name, size = 20) => s('svg', { viewBox: '0 0 24 24', width: size, height: size, class: 'icon', 'aria-hidden': 'true' }, paths[name].map(d => s('path', { d })))

const names = {
  codex: 'Codex', claude: 'Claude', opus: 'Claude Opus', fable: 'Claude Fable', agy: 'Antigravity', grok: 'Grok', glm: 'GLM',
  openai: 'OpenAI', anthropic: 'Anthropic', devin: 'Devin', local: 'Local model', ollama: 'Ollama', search: 'Search worker',
}
const windows = { session: 'Session', short: 'Short window', week: 'Weekly', day: 'Daily', primary: 'Primary', secondary: 'Secondary', grant: 'Credits' }
const pretty = id => id.replace(/[_-]/g, ' ').replace(/^./, c => c.toUpperCase())
const workerName = id => names[id] ?? (id.endsWith('-qwen') ? 'Qwen, ' + pretty(id.slice(0, -5)) : id.startsWith('devin-') ? 'Devin, ' + pretty(id.slice(6)) : pretty(id))
const jobName = id => id.startsWith('find-') ? 'Repair ' + id.slice(5, 13) : id.replace(/([a-f0-9]{8})[a-f0-9]{25,}/g, '$1…')
function brand(id) {
  const base = id.split('-')[0]
  if (id.includes('qwen')) return 'qwen'
  return { opus: 'claude', fable: 'claude', duet: 'claude', claude: 'claude', codex: 'codex', agy: 'antigravity', google: 'gemini', gemini: 'gemini',
    grok: 'grok', devin: 'devin', ollama: 'ollama', openai: 'openai', anthropic: 'anthropic', glm: 'zai' }[base]
}
const mark = (id, size = 22) => brand(id) ? h('img', { src: '/brands/' + brand(id) + '.svg', width: size, height: size, alt: '', class: 'mark ' + brand(id) }) : icon('chip', size)
function meter(id) {
  const parts = id.split('-'), last = parts.at(-1)
  const owner = { google: 'Google', duet: 'Claude Duet' }[parts[0]] ?? names[parts[0]] ?? pretty(parts[0])
  return { owner: parts.length > 2 ? owner + ' ' + pretty(parts.slice(1, -1).join(' ')) : owner, window: parts.length > 1 ? windows[last] ?? pretty(last) : 'Allowance' }
}

const seconds = () => Date.now() / 1000
function duration(total) {
  const n = Math.max(0, Math.floor(total))
  return n >= 86400 ? Math.floor(n / 86400) + 'd ' + Math.floor(n % 86400 / 3600) + 'h' : n >= 3600 ? Math.floor(n / 3600) + 'h ' + Math.floor(n % 3600 / 60) + 'm' : n >= 60 ? Math.floor(n / 60) + 'm' : n + 's'
}
const ago = at => seconds() - at < 5 ? 'Just now' : duration(seconds() - at) + ' ago'
const clock = n => Math.floor(n / 60) + ':' + String(Math.floor(n % 60)).padStart(2, '0')
const count = (n, one, many = one + 's') => n + ' ' + (n === 1 ? one : many)
const time = at => new Date(at * 1000).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })

let device = localStorage.getItem(KEY)
let data = null, tab = 'now', offline = false, skew = 0

class Refused extends Error {}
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
    toast(err instanceof Refused ? err.message : 'Can’t reach your computer', true)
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
          error.textContent = err instanceof Refused ? err.message : 'Can’t reach your computer'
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
  void loop()
}
function show(next) {
  tab = next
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

let running = false, timer
async function loop() {
  if (running) return
  running = true
  while (device) {
    if (!document.hidden) await poll()
    const wait = document.hidden ? 20_000 : data?.queue.consumer_active ? 2000 : 5000
    await new Promise(resolve => { timer = { id: setTimeout(resolve, wait), resolve } })
  }
  running = false
}
document.addEventListener('visibilitychange', () => { if (!document.hidden && timer) { clearTimeout(timer.id); timer.resolve() } })
async function poll() {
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
    offline = err instanceof Refused ? err.message : 'Can’t reach your computer. Trying again.'
    draw()
  }
}
const now = () => seconds() + skew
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
  head.replaceChildren(h('img', { src: '/spool.svg', width: 28, height: 28, alt: 'Spool' }), h('strong', null, data?.name ?? 'Spool'),
    h('span', { class: 'state ' + (offline ? 'bad' : tone) }, h('i'), offline ? 'Offline' : label))
  if (!data) { view.replaceChildren(h('p', { class: 'empty' }, offline || 'Reading your fleet…')); shown = {}; return }
  if (view.firstChild?.className === 'empty' && !Object.keys(shown).length) view.replaceChildren()
  if (tab !== 'leader') section('offline', offline, () => offline && h('p', { class: 'notice' }, offline))
  ;({ now: drawNow, jobs: drawJobs, usage: drawUsage, leader: () => {} })[tab]()
}

// ---- Now ----
function drawNow() {
  const q = data.queue, live = open()
  const waiting = q.counts.queued ?? 0
  section('hero', [live.length, q, data.can.start], () => {
    const title = live.length ? count(live.length, 'agent') + ' working' : q.consumer_active ? 'Listening for work' : q.paused ? 'Paused' : 'Nothing running'
    const done = q.counts.verified ?? 0
    const facts = [done && count(done, 'verified change'), waiting && waiting + ' waiting'].filter(Boolean).join(', ') || (data.jobs.length ? 'No verified changes yet' : 'Add a job from your computer to begin')
    return h('section', { class: 'hero' }, h('h1', null, title), h('p', null, facts), controls())
  })
  section('live', live.map(({ run, call }) => [run.run, call.worker, call.step, call.role]), () => live.length > 0 && h('section', { class: 'cards', 'aria-label': 'Working now' }, live.map(({ run, call }) =>
    h('article', null, mark(call.worker, 32),
      h('div', null, h('b', null, workerName(call.worker)), h('p', null, call.role === 'reader' ? 'Reviewing ' : 'Writing ', run.job ? jobName(run.job) : 'a leader reply')),
      h('time', { 'data-since': call.start }, clock(Math.max(0, now() - call.start))),
      run.job && h('button', { class: 'quiet', onclick: () => job(run.job) }, icon('note', 16), 'Steer')))))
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
    [...by].map(([worker, items]) => h('div', { class: 'lane' }, mark(worker, 20),
      h('div', { role: 'img', 'aria-label': workerName(worker) + ', ' + count(items.length, 'call') }, items.map(({ run, call }) => {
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
const groups = [['Needs you', ['held', 'uncertain', 'interrupted', 'blocked', 'paused']], ['Working', ['running']], ['Waiting', ['queued']], ['Finished', null]]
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
          h('span', null, h('b', null, jobName(j.id)), h('small', { class: tones[j.status] ?? '' }, pretty(j.status) + (j.notes ? ', ' + count(j.notes, 'note') : ''))), h('time', null, ago(j.updated_at - skew))))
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
const noteState = { waiting: 'Waiting for the next agent call', sent: 'Sent', too_large: 'Too large for this agent', unread: 'The job ended before any agent read it' }
function job(id) {
  const body = h('div', { class: 'job' }, h('p', { class: 'soft' }, 'Reading this job…'))
  const close = sheet(jobName(id), () => body)
  let last
  async function refresh() {
    let about
    try { about = await api('jobs/' + encodeURIComponent(id)) } catch (err) {
      if (!last) body.replaceChildren(h('p', { class: 'soft' }, err instanceof Refused ? err.message : 'Can’t reach your computer'))
      return
    }
    const row = data?.jobs.find(j => j.id === id)
    const key = JSON.stringify([about, row])
    if (key === last) return
    const draft = body.querySelector('textarea')?.value ?? '', focused = document.activeElement?.tagName === 'TEXTAREA'
    last = key
    const { notes } = about
    const button = h('button', { class: 'round send', 'aria-label': 'Send note', disabled: !draft.trim() }, icon('send'))
    const box = h('textarea', { rows: 2, placeholder: 'Tell the agents something…', 'aria-label': 'Note to this job’s agents', oninput: () => { button.disabled = !box.value.trim() } })
    box.value = draft
    button.onclick = async () => { if (await act(button, 'note', { id, text: box.value }, 'Note saved for the next agent call')) { box.value = ''; await refresh() } button.disabled = !box.value.trim() }
    body.replaceChildren(
      ...[row && h('p', { class: 'status ' + (tones[row.status] ?? '') }, h('i'), pretty(row.status), row.calling && ', ' + workerName(row.calling.workers[0]) + ' is on it'),
        h('p', { class: 'goal' }, about.goal),
        h('p', { class: 'soft' }, count(about.files.length, 'file') + ' in scope'),
        notes.notes.length > 0 && h('ul', { class: 'notes' }, notes.notes.map(n => h('li', null, h('p', null, n.text),
          h('small', null, n.state === 'sent' ? 'Read by ' + [...new Set(n.recipients.map(r => workerName(r.worker)))].join(', ') : noteState[n.state])))),
        notes.open && notes.remaining > 0 && h('div', { class: 'compose' }, box, button),
        notes.open && h('p', { class: 'soft small' }, 'Agents see a note at their next call, not in the middle of one.'),
        row?.status === 'held' && h('button', { class: 'wide', onclick: e => act(e.currentTarget, 'queue', { action: 'retry', id }, 'Back in the queue').then(ok => ok && close()) }, 'Try again'),
        row?.status === 'queued' && h('button', { class: 'wide danger', onclick(e) {
          const b = e.currentTarget
          if (b.dataset.sure) return act(b, 'queue', { action: 'cancel', id }, 'Job canceled').then(ok => ok && close())
          b.dataset.sure = 'yes'; b.textContent = 'Tap again to cancel this job'
        } }, 'Cancel job')].filter(Boolean))
    if (focused) body.querySelector('textarea')?.focus()
  }
  void refresh()
  const every = setInterval(() => body.isConnected ? refresh() : clearInterval(every), 3000)
}

// ---- Usage ----
function left(w) {
  const at = now()
  if (w.failed || w.expired || [w.valid_until, w.reset_at, w.expires_at].some(t => t != null && t <= at)) return null
  if (w.observed_remaining_bps != null) return w.observed_remaining_bps / 100
  return w.kind !== 'observed' && w.used != null && w.limit > 0 ? Math.max(0, 100 - w.used * 100 / w.limit) : null
}
// Thread thickness is the reading, as on the desktop. A missing reading shows
// a bare, dashed core instead of an empty spool.
function gauge(share) {
  const half = share ? 7.5 + share / 100 * 15.5 : 0
  return s('svg', { viewBox: '0 0 60 66', class: 'gauge' + (share == null ? ' unread' : ''), 'aria-hidden': 'true' },
    s('rect', { class: 'core', x: 24, y: 9, width: 12, height: 48 }),
    half > 0 && Array.from({ length: 7 }, (_, i) => s('rect', { class: 'thread', x: 30 - half, width: half * 2, y: 12.4 + i * 6.1, height: 5, rx: 2.5, transform: `rotate(-5 30 ${14.9 + i * 6.1})` })),
    s('rect', { class: 'flange', x: 3, y: 2, width: 54, height: 7.5, rx: 3.75 }), s('rect', { class: 'flange', x: 3, y: 56.5, width: 54, height: 7.5, rx: 3.75 }))
}
function drawUsage() {
  section('usage', [data.allowances, Math.floor(now() / 60)], () => {
    const rows = Object.entries(data.allowances).map(([id, w]) => ({ id, w, share: left(w) }))
      .sort((a, b) => (a.share == null) - (b.share == null) || (a.w.reset_at ?? a.w.expires_at ?? 9e12) - (b.w.reset_at ?? b.w.expires_at ?? 9e12))
    if (!rows.length) return h('p', { class: 'empty' }, 'No allowances are tracked in this factory.')
    return h('section', null, h('h1', null, 'What’s left'), h('ul', { class: 'spools' }, rows.map(({ id, w, share }) => {
      const { owner, window } = meter(id), end = w.reset_at ?? w.expires_at
      return h('li', { class: 'panel', 'data-thread': brand(id) ?? '' }, gauge(share), h('div', null,
        h('span', { class: 'owner' }, mark(id, 18), owner), h('strong', { class: share != null && share <= 10 ? 'warn' : '' }, share == null ? 'No reading' : (share < 10 && share % 1 ? share.toFixed(1) : Math.round(share)) + '%'),
        h('small', null, window), h('small', null, share == null ? 'Refresh on your computer' : end == null ? 'No reset date' : (w.reset_at ? 'Resets in ' : 'Ends in ') + duration(end - now()))))
    })))
  })
}

// ---- Leader ----
function leaderView() {
  const log = h('div', { class: 'chat', 'aria-live': 'polite' }, h('p', { class: 'empty' }, 'Reading the conversation…'))
  const button = h('button', { class: 'round send', 'aria-label': 'Send', disabled: true }, icon('send'))
  const box = h('textarea', { rows: 1, placeholder: 'Message the leader…', 'aria-label': 'Message the leader', oninput: () => { button.disabled = !box.value.trim() } })
  let sending = '', last
  async function refresh() {
    let report
    try { report = await api('leader') } catch { return }
    const asking = report.asking?.message ?? sending
    const key = JSON.stringify([report.turns, asking])
    if (key === last) return
    last = key
    const turns = [...report.turns].reverse().filter(t => t.message && t.id !== report.asking?.id)
    log.replaceChildren(...turns.flatMap(t => [h('p', { class: 'mine' }, t.message), h('div', { class: 'reply' }, t.writer && h('span', { class: 'owner' }, mark(t.writer, 16), workerName(t.writer)), t.answer ?? 'No answer. The turn ended as ' + t.status + '.')]),
      ...(asking ? [h('p', { class: 'mine' }, asking), h('div', { class: 'reply thinking', role: 'status' }, 'Thinking…')] : []))
    if (!log.childNodes.length) log.append(h('p', { class: 'empty' }, 'Ask what to run next, what is blocked, or how the fleet is doing.'))
    scrollTo(0, document.body.scrollHeight)
  }
  button.onclick = async () => {
    sending = box.value; box.value = ''
    // `act` disables the button itself, and ignores one already disabled.
    const reply = act(button, 'leader', { message: sending })
    void refresh()
    const ok = await reply
    if (!ok && !box.value) box.value = sending
    sending = ''; button.disabled = !box.value.trim()
    void refresh()
  }
  view.replaceChildren(log, h('div', { class: 'compose dock' }, box, button))
  void refresh()
  const every = setInterval(() => log.isConnected ? document.hidden || refresh() : clearInterval(every), 2500)
}

const code = /^#pair=([0-9A-Za-z-]{8,11})$/.exec(location.hash)?.[1]
if (location.hash) history.replaceState(null, '', '/')
if (code) { device = null; pairing(code.length === 8 ? code.slice(0, 4) + '-' + code.slice(4) : code) }
else if (device) start()
else pairing()
