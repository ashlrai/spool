'use strict'
const one = (s, el = document) => el.querySelector(s)
const all = (s, el = document) => [...el.querySelectorAll(s)]

/* Android reports Linux; iPad reports Mac. Neither has the app. */
function system({userAgent, maxTouchPoints}) {
  const [name] = userAgent.match(/iPhone|Mac|Windows|Linux(?!; Android)/) ?? []
  return name === 'iPhone' || name === 'Mac' && maxTouchPoints > 1 ? undefined : name
}

async function get(part) {
  const name = system(navigator)
  if (!name) return
  const choice = one(`[value="${name}"]`, part), hero = one('#download')
  choice.checked = true
  hero.textContent = 'Choose installer'
  const files = one(`[data-system="${name}"] .files`, part)
  try {
    const {architecture, bitness} = await navigator.userAgentData?.getHighEntropyValues(['architecture', 'bitness']) ?? {}
    if (bitness !== '64') return
    const links = all('a', files), link = links.find(el => el.dataset.chip === architecture)
    if (!link || !choice.checked) return
    for (const el of links) el.classList.toggle('button', el === link)
    if (!files.matches(':focus-within')) files.prepend(link)
    if (name === 'Linux' && !/\b(Debian|Ubuntu)\b/i.test(navigator.userAgent)) return
    hero.replaceChildren(one('.mark', choice.parentNode).cloneNode(), one('b', link).textContent)
    hero.href = link.href
    hero.onclick = () => part.scrollIntoView()
    part.addEventListener('change', () => {
      hero.textContent = 'Choose installer'
      hero.href = '#get'
      hero.onclick = null
    }, {once:true})
  } catch {}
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
  if ('send' in box.dataset && navigator.share && navigator.maxTouchPoints) add('Send', () => navigator.share({text: text()}).catch(() => {}))
  box.append(status)
}

const phone=one('.phone-device')
if(phone){
  const load=()=>import(phone.dataset.preview).catch(()=>{})
  if('IntersectionObserver' in window){
    const observer=new IntersectionObserver(([entry])=>{if(entry.isIntersecting){observer.disconnect();load()}},{rootMargin:'200px'})
    observer.observe(phone)
  }else load()
}

const fleetMap=one('#fleet-map')
fleetMap?.addEventListener('keydown',event=>{
  if(fleetMap.scrollWidth<=fleetMap.clientWidth)return
  const step={ArrowLeft:-80,ArrowRight:80,Home:-fleetMap.scrollWidth,End:fleetMap.scrollWidth}[event.key]
  if(step===undefined)return
  event.preventDefault()
  fleetMap.scrollLeft+=step
})

/* Example factory. Move only the marks while the loop is visible. */
const factory = one('.factory-illustration')
if (factory && 'IntersectionObserver' in window) {
  const beads = all('.factory-bead', factory)
  const front = one('.factory-front', factory), rear = one('.factory-rear', factory)
  const pause = one('.factory-pause', factory), motion = matchMedia('(prefers-reduced-motion: reduce)')
  let turn, length
  const sidebar = one('.factory-rings'), rings = all('details', sidebar)
  for (const ring of rings) ring.addEventListener('toggle', () => {
    if (ring.open) for (const sibling of rings) if (sibling !== ring) sibling.open = false
  })
  sidebar.addEventListener('keydown', event => {
    if (event.key === 'Escape') for (const ring of rings) ring.open = false
  })
  let visible = false, away = false, stopped = false, frame = 0, last, phase = 0
  const allowed = () => visible && !away && !stopped && !motion.matches && !document.hidden
  function tick(now) {
    frame = 0
    if (!allowed()) return
    // Measure only on the first visible frame. Home follows the rear path in reverse.
    if (!length) {
      turn = front.getTotalLength()
      length = turn + rear.getTotalLength()
    }
    if (last !== undefined) phase = (phase + Math.min(now - last, 64) / 18000) % 1
    last = now
    for (const bead of beads) {
      const at = length * ((Number(bead.dataset.phase) + phase) % 1)
      const {x, y} = at < turn ? front.getPointAtLength(at) : rear.getPointAtLength(length - at)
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
    pause.textContent = stopped ? '▶' : 'Ⅱ'
    pause.title = stopped ? 'Resume motion' : 'Pause motion'
    pause.setAttribute('aria-label', pause.title)
    reconcile()
  })
  if (motion.addEventListener) motion.addEventListener('change', reconcile)
  else motion.addListener(reconcile)
  document.addEventListener('visibilitychange', reconcile)
  window.addEventListener('pagehide', () => { away = true; reconcile() })
  window.addEventListener('pageshow', () => { away = false; reconcile() })
  reconcile()
}
