/* This is an offline example. Only local pictures and their captured SVG
   artwork are used here. There is no pairing, factory state or action API. */
function previewPhone({ loop, tabs }) {
  const phone = document.querySelector('.phone-device')
  if (!phone) return
  const style = document.createElement('link')
  style.rel = 'stylesheet'
  style.href = phone.dataset.style
  style.onload = () => {
    const stage = phone.closest('.phone-stage')
    const glass = phone.querySelector('.phone-glass')
    const screen = phone.querySelector('.phone-screen')
    const source = screen.querySelector('source'), image = screen.querySelector('img')
    const dark = matchMedia(source.media), reduced = matchMedia('(prefers-reduced-motion: reduce)')
    const views = [
      image.alt,
      'Inbox: one decision about a sample export that passed its checks.',
      'Jobs: six running, three waiting and one verified example job.',
      'Usage: four example allowances, reset times and computer capacity.',
      'Leader: a sample answer about the export and the next three jobs.',
    ]
    const side = '<i class="phone-side"></i><i class="phone-shutter"></i>'
    stage.insertAdjacentHTML('afterbegin',
      '<div class="phone-back" aria-hidden="true"><div class="phone-lenses"><i></i><i></i><i></i>' +
      '<b class="phone-flash"></b><b class="phone-mic"></b><b class="phone-depth"></b></div>' +
      '<div class="phone-controls">' + side + '</div></div>')
    phone.insertAdjacentHTML('afterbegin',
      '<div class="phone-controls" aria-hidden="true"><i class="phone-action"></i>' +
      '<i class="volume-up"></i><i class="volume-down"></i>' + side + '</div>')
    glass.insertAdjacentHTML('afterbegin',
      '<div class="phone-status" aria-hidden="true"><span>9:41</span><i class="phone-camera"></i>' +
      '<span class="phone-reception"><i></i><i></i><i></i><i></i>' +
      '<svg viewBox="0 0 16 12" width="14" height="12"><path d="M1 4Q8 -2 15 4M3.6 6.6Q8 2.8 12.4 6.6M6 9Q8 7.3 10 9L8 11Z"/></svg><b></b></span></div>')
    glass.insertAdjacentHTML('beforeend',
      '<div class="phone-tabs" role="group" aria-label="Explore phone views">' + tabs + '<i aria-hidden="true"></i></div>' +
      '<div class="phone-swipe" aria-hidden="true"></div>')
    screen.insertAdjacentHTML('beforeend',
      '<button class="phone-inbox" type="button" aria-label="Open the example inbox"></button>' +
      '<button class="phone-motion" type="button" hidden aria-label="Pause example animation">' + loop + '</button>')
    const bar = glass.querySelector('.phone-tabs'), buttons = [...bar.querySelectorAll('button')]
    const inbox = screen.querySelector('.phone-inbox'), motion = screen.querySelector('.phone-motion')
    // Keep the recorded SVG's paths, mask, counts, marks and orbit intact.
    motion.querySelector('defs').insertAdjacentHTML('beforeend',
      '<linearGradient id="phone-thread" x1="0" y1="0" x2="1" y2="1">' +
      '<stop offset="0"/><stop offset=".5"/><stop offset="1"/></linearGradient>')
    motion.querySelector('.home-front').setAttribute('stroke', 'url(#phone-thread) #495be1')
    const caption = phone.closest('figure').querySelector('figcaption')
    const tip = matchMedia('(pointer: coarse)').matches ? 'Read-only demo. Tap a tab or swipe.' : 'Try the tabs in this read-only demo.'
    caption.textContent = tip
    const names = buttons.map(button => button.querySelector('span').textContent)
    let current = 0, pending, visible = false, paused = false, ready = false
    // An entry turn plays once. A change to reduced motion cancels it for good.
    if (!reduced.matches && 'IntersectionObserver' in window) stage.classList.add('turn')
    function reconcile() {
      if (reduced.matches) stage.classList.remove('turn')
      screen.classList.toggle('home', current === 0)
      motion.hidden = current !== 0 || reduced.matches || !ready
      motion.classList.toggle('running', visible && !motion.hidden && !paused && !document.hidden)
    }
    // The still underneath already includes the loop. Wait for every local
    // mark to decode before replacing it, even on a slow connection.
    Promise.all([...motion.querySelectorAll('image')].map(mark => {
      const preload = new Image()
      preload.src = mark.getAttribute('href')
      return preload.decode()
    })).then(() => { ready = true; reconcile() }).catch(() => {})
    motion.onclick = () => {
      paused = !paused
      motion.setAttribute('aria-label', paused ? 'Play example animation' : 'Pause example animation')
      motion.classList.toggle('paused', paused)
      reconcile()
    }
    if (reduced.addEventListener) reduced.addEventListener('change', reconcile)
    else reduced.addListener(reconcile)
    document.addEventListener('visibilitychange', reconcile)
    function onScreen(inside) {
      visible = inside
      if (visible) stage.classList.add('revealed')
      reconcile()
    }
    if ('IntersectionObserver' in window) {
      new IntersectionObserver(([entry]) => onScreen(entry.intersectionRatio >= .08), { threshold: .08 }).observe(screen)
    } else onScreen(true)

    // The picture follows the theme on its own. The pending preload must
    // follow it too, without moving focus or waiting for the old download.
    function followTheme() {
      if (pending && pending.dark !== dark.matches) select(pending.next)
    }
    if (dark.addEventListener) dark.addEventListener('change', followTheme)
    else dark.addListener(followTheme)

    // Keep the last complete view while a new picture loads. A later tap
    // wins if the visitor changes their mind before the download finishes.
    async function select(next, focus = false) {
      pending = null
      if (focus) {
        const button = buttons[next]
        button.focus({ preventScroll: true })
        // The inbox shortcut can be in view while the tabs are below the fold.
        if (button.matches(':focus-visible')) bar.scrollIntoView({ block: 'nearest', behavior: 'instant' })
      }
      caption.textContent = tip
      if (next === current) return
      const request = { next, dark: dark.matches }
      pending = request
      const path = '/images/phone' + (next ? '-' + names[next].toLowerCase() : '')
      const picture = new Image()
      picture.src = path + (request.dark ? '-dark' : '') + '.webp'
      let failed = false
      try { await picture.decode() } catch { failed = true }
      if (request !== pending) return
      pending = null
      // The media query can change before its change event arrives.
      if (request.dark !== dark.matches) return select(next)
      if (failed) {
        caption.textContent = 'This view could not load. Try another tab.'
        return
      }
      const direction = next > current ? 1 : -1
      current = next
      source.srcset = path + '-dark.webp'
      image.src = path + '.webp'
      image.alt = views[next]
      buttons.forEach((button, i) => button.setAttribute('aria-pressed', String(i === next)))
      inbox.hidden = next !== 0 && next !== 4
      inbox.classList.toggle('leader', next === 4)
      reconcile()
      if (!reduced.matches && screen.animate) {
        screen.animate([{ opacity: .76, transform: 'translateX(' + direction * 6 + 'px)' },
          { opacity: 1, transform: 'translateX(0)' }], { duration: 170, easing: 'ease-out' })
      }
    }
    buttons.forEach((button, i) => {
      button.type = 'button'
      button.setAttribute('aria-label', names[i])
      button.setAttribute('aria-pressed', String(i === current))
      button.onclick = () => select(i)
      button.onkeydown = event => {
        const next = { ArrowLeft: (i + 4) % 5, ArrowRight: (i + 1) % 5, Home: 0, End: 4 }[event.key]
        if (next === undefined) return
        event.preventDefault()
        select(next, true)
      }
    })
    inbox.onclick = () => select(1, true)
    // Keep vertical scrolling and zoom native. Only a distinct horizontal
    // swipe across the screen changes the view, with no wrap at either end.
    let start
    screen.onpointerdown = event => {
      start = event.pointerType === 'touch' && event.isPrimary ? event : null
    }
    screen.onpointercancel = () => { start = null }
    screen.onpointerup = event => {
      if (!start || start.pointerId !== event.pointerId) return
      const dx = event.clientX - start.clientX, dy = event.clientY - start.clientY
      start = null
      if (Math.abs(dx) < 48 || Math.abs(dx) < 2 * Math.abs(dy)) return
      const next = current - Math.sign(dx)
      if (buttons[next]) select(next)
    }
  }
  document.head.append(style)
}
