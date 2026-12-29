/* Explore captured example views without connecting to a factory. */
const phone = document.querySelector('.phone-device')
const one = (s, el) => el.querySelector(s), all = (s, el) => [...el.querySelectorAll(s)]
if (phone) {
  const picture = one('picture', phone), image = one('img', picture), source = one('source', picture)
  const style = document.createElement('link')
  style.rel = 'stylesheet'; style.href = phone.dataset.style
  style.onload = () => {
    // Only static decorative markup and controls; the example never connects to a host.
    phone.insertAdjacentHTML('beforeend', `<div class="phone-glass">
      <div class="phone-status" aria-hidden="true"><span>9:41</span><i class="phone-camera"></i><span class="phone-reception"><i></i><i></i><i></i><i></i><b></b></span></div>
      <div class="phone-screen"><div class="phone-tabs" role="group" aria-label="Explore phone views"></div></div>
      <div class="phone-swipe" aria-hidden="true"></div>
    </div>`)
    const screen = one('.phone-screen', phone), tabs = one('.phone-tabs', screen)
    screen.prepend(picture)
    const views = {
      home: 'Home: two agents working, one inbox decision and Pause and Stop controls.',
      inbox: 'Inbox: review a sample export, accept its result or request another pass.',
      jobs: 'Jobs: two running, three waiting and one verified example job.',
      usage: 'Usage: example Claude and Codex weekly limits, reset times and computer capacity.',
      leader: 'Leader: a sample conversation about what to run next, with the message composer.',
    }
    for (const [view, alt] of Object.entries(views)) {
      const button = document.createElement('button')
      button.type = 'button'
      button.setAttribute('aria-label', alt.split(':')[0])
      button.setAttribute('aria-pressed', String(view === 'home'))
      tabs.append(button)
      button.onclick = () => {
        if (button.getAttribute('aria-pressed') === 'true') return
        const path = '/images/phone' + (view === 'home' ? '' : '-' + view)
        source.srcset = path + '-dark.webp'
        image.src = path + '.webp'
        image.alt = alt
        for (const next of all('button', tabs)) next.setAttribute('aria-pressed', String(next === button))
      }
    }
  }
  document.head.append(style)
}
