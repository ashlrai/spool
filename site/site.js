'use strict'
const one = (s, el = document) => el.querySelector(s)
const all = (s, el = document) => [...el.querySelectorAll(s)]

/* Android reports Linux; iPad reports Mac. Neither has the app. */
function system({userAgent, maxTouchPoints}) {
  const [name] = userAgent.match(/iPhone|Mac|Windows|Linux(?!; Android)/) ?? []
  return name === 'iPhone' || name === 'Mac' && maxTouchPoints > 1 ? undefined : name
}

/* The hero offers the visitor's system and processor, when known. */
async function get(part) {
  const name = system(navigator)
  if (!name) return
  const choice = one(`[value="${name}"]`, part), hero = one('#download')
  choice.checked = true
  const files = one(`[data-system="${name}"] .files`, part), show = () => { hero.href = one('.button', files).href }
  hero.replaceChildren(one('.mark', choice.parentNode).cloneNode(), one('.button b', files).textContent)
  hero.onclick = () => part.scrollIntoView() // What happens at the first start is told there.
  show()
  const {architecture} = await navigator.userAgentData?.getHighEntropyValues(['architecture']) ?? {}
  const link = one(`[data-chip="${architecture}"]`, files)
  if (!link) return
  for (const el of all('a', files)) el.classList.toggle('button', el === link)
  files.prepend(link)
  show()
}
if (one('#get')) get(one('#get'))

for (const box of all('.copy')) {
  const text = () => one('code', box).textContent, add = (name, act) => {
    const button = document.createElement('button')
    button.className = 'button'
    button.textContent = name
    button.onclick = () => act(button)
    box.append(button)
  }
  const status = document.createElement('output')
  add('Copy', async button => {
    try {
      await navigator.clipboard.writeText(text())
    } catch {
      button.textContent = 'Copy'
      status.textContent = 'Copy unavailable. Select and copy the text.'
      return
    }
    status.textContent = ''
    button.textContent = 'Copied'
    setTimeout(() => { button.textContent = 'Copy' }, 1600)
  })
  // Phones can share the prompt.
  if ('send' in box.dataset && navigator.share && navigator.maxTouchPoints) add('Send', () => navigator.share({text: text()}).catch(() => {}))
  box.append(status)
}

/* Local email draft; visitor decides whether to send. */
function enterpriseDraft(team, inquiry) {
  const body = [team.trim() && `Team: ${team.trim()}`, inquiry.trim()].filter(Boolean).join('\n\n').replace(/\r\n?|\n/g, '\r\n')
  return `mailto:support@ashlr.ai?subject=${encodeURIComponent('Spool enterprise inquiry')}&body=${encodeURIComponent(body)}`
}
const contact = one('#enterprise-form')
if (contact) {
  const team = one('#enterprise-team', contact), message = one('#enterprise-message', contact), status = one('#enterprise-status', contact)
  message.addEventListener('input', () => message.setCustomValidity(''))
  contact.addEventListener('submit', event => {
    event.preventDefault()
    if (!message.value.trim()) {
      message.setCustomValidity('Please enter a short inquiry.')
      message.reportValidity()
      return
    }
    try {
      const draft = document.createElement('a')
      draft.href = enterpriseDraft(team.value, message.value)
      draft.click()
      status.textContent = 'Review the draft in your email app. If it did not open, use the email address above.'
    } catch {
      status.textContent = 'The draft could not open. You can email support@ashlr.ai directly.'
    }
  })
  contact.hidden = false
}

/* Dated illustration: move beads, never numbers; pause offscreen, hidden or on reduced motion. */
const factory = one('.factory-illustration')
if (factory && 'IntersectionObserver' in window) {
  const loop = one('.factory-track', factory), beads = all('.factory-bead', factory)
  const pause = one('.factory-pause', factory), motion = matchMedia('(prefers-reduced-motion: reduce)')
  const length = loop.getTotalLength()
  let visible = false, away = false, stopped = false, frame = 0, last, phase = 0
  const allowed = () => visible && !away && !stopped && !motion.matches && !document.hidden
  function tick(now) {
    frame = 0
    if (!allowed()) return
    if (last !== undefined) phase = (phase + Math.min(now - last, 64) / 12000) % 1
    last = now
    for (const bead of beads) {
      const {x, y} = loop.getPointAtLength(length * ((Number(bead.dataset.phase) + phase) % 1))
      bead.setAttribute('transform', `translate(${x} ${y})`)
    }
    frame = requestAnimationFrame(tick)
  }
  function reconcile() {
    pause.hidden = motion.matches
    if (allowed()) {
      if (!frame) frame = requestAnimationFrame(tick)
    } else {
      if (frame) cancelAnimationFrame(frame)
      frame = 0
      last = undefined
    }
  }
  const intersection = new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting
    reconcile()
  }, {threshold: 0})
  intersection.observe(one('.factory-loop', factory))
  pause.addEventListener('click', () => {
    stopped = !stopped
    pause.textContent = stopped ? 'Resume motion' : 'Pause motion'
    reconcile()
  })
  if (motion.addEventListener) motion.addEventListener('change', reconcile)
  else motion.addListener(reconcile)
  document.addEventListener('visibilitychange', reconcile)
  window.addEventListener('pagehide', () => { away = true; reconcile() })
  window.addEventListener('pageshow', () => { away = false; reconcile() })
  reconcile()
}
