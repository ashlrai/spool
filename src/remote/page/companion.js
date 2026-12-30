// The companion on a phone. It reads the same pairing as the rest of the page
// and asks only this computer. Everything shown is placed as text.
const LATE = 15
const dyes = {
  claude: '#e8937a', 'claude-code': '#e8937a', 'claude-duet': '#e8937a', anthropic: '#cfa183',
  gemini: '#6aa6ff', antigravity: '#6aa6ff', codex: '#9a91ff', openai: '#3cc79f',
  devin: '#4fd6bd', grok: '#c3cade',
}
const dye = mark => dyes[mark] ?? '#c3cade'
const answer = document.getElementById('answer')
const list = document.getElementById('threads')
const problem = document.getElementById('problem')
const canvas = document.getElementById('picture')
let device = localStorage.getItem('spool.device')
let scene = null, skew = 0

function words(next) {
  if (!next) return 'Status unknown'
  if (next.running === 1) return '1 job at work'
  if (next.running > 1) return next.running + ' jobs at work'
  return next.waits ? 'Something waits for you' : 'At rest'
}
function line(thread) {
  const row = document.createElement('li')
  const name = document.createElement('b')
  const state = document.createElement('span')
  name.textContent = thread.name
  if (thread.passed === null) {
    row.className = 'work'
    state.textContent = thread.agent ? thread.agent + ', at work' : 'At work'
  } else if (thread.passed) {
    row.className = 'passed'
    state.textContent = 'Passed'
  } else {
    row.className = 'failed'
    state.textContent = 'Failed'
  }
  row.append(name, state)
  return row
}
function draw(next, now) {
  const to = canvas.getContext?.('2d')
  if (!to) return
  const w = canvas.width, h = canvas.height
  const dark = matchMedia('(prefers-color-scheme: dark)').matches
  to.clearRect(0, 0, w, h)
  const threads = next?.threads ?? []
  const work = threads.filter(t => t.passed === null)
  const over = threads.filter(t => t.passed !== null)
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches
  work.forEach((thread, i) => {
    const y = 28 + (i + 0.5) * ((h - 56) / Math.max(work.length, 1))
    to.strokeStyle = dye(thread.mark)
    to.lineWidth = 3
    to.beginPath()
    to.moveTo(16, y)
    to.lineTo(w - 48, y)
    to.stroke()
    if (!calm) {
      const x = 16 + ((now * 40 + i * 18) % (w - 80))
      to.fillStyle = dye(thread.mark)
      to.beginPath()
      to.arc(x, y, 5, 0, Math.PI * 2)
      to.fill()
    }
  })
  over.slice(0, 6).forEach((thread, i) => {
    const y = 24 + i * 28
    to.strokeStyle = thread.passed ? dye(thread.mark) : (dark ? '#f0a0aa' : '#b23c4a')
    to.lineWidth = 2
    to.beginPath()
    to.moveTo(w - 40, y)
    to.lineTo(w - 16, y)
    to.stroke()
    to.fillStyle = to.strokeStyle
    if (thread.passed) {
      to.beginPath()
      to.arc(w - 16, y, 5, 0, Math.PI * 2)
      to.fill()
    } else {
      to.beginPath()
      to.moveTo(w - 22, y - 6)
      to.lineTo(w - 10, y)
      to.lineTo(w - 22, y + 6)
      to.stroke()
    }
  })
  if (next?.waits) {
    to.fillStyle = dark ? '#e2e5ec' : '#192233'
    to.font = '600 16px system-ui,sans-serif'
    to.fillText('(!)', 16, 18)
  }
}
function paint(next) {
  scene = next
  answer.textContent = words(next)
  const threads = next?.threads ?? []
  list.replaceChildren(...threads.map(line))
  canvas.hidden = !threads.length
  if (threads.length) draw(next, Date.now() / 1000 + skew)
}
function showProblem(text) {
  problem.hidden = !text
  problem.textContent = text
}
async function look() {
  if (!device) {
    paint(null)
    showProblem('Pair this phone on the Spool page, then open the companion again.')
    return
  }
  try {
    const reply = await fetch('/api/companion', {
      cache: 'no-store',
      signal: AbortSignal.timeout?.(LATE * 1000),
      headers: { authorization: 'Bearer ' + device },
    })
    const body = await reply.json()
    if (reply.status === 401) {
      device = null
      paint(null)
      showProblem('Pair this phone again.')
      return
    }
    if (!reply.ok) throw Error(body.error || 'Can’t reach your computer')
    skew = body.as_of - Date.now() / 1000
    paint(body)
    showProblem('')
  } catch {
    showProblem(scene ? 'Can’t reach your computer. The last picture is still here.' : 'Can’t reach your computer.')
  }
}
function start() {
  look()
  setInterval(look, 2500)
  const tick = () => {
    const moving = scene?.threads.some(t => t.passed === null)
    if (moving && !matchMedia('(prefers-reduced-motion: reduce)').matches) {
      draw(scene, Date.now() / 1000 + skew)
      setTimeout(tick, 80)
    } else setTimeout(tick, 400)
  }
  tick()
}
if (answer && document.querySelector) start()
