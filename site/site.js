'use strict'
const one = (s, el = document) => el.querySelector(s)
const all = (s, el = document) => [...el.querySelectorAll(s)]

/* A phone and a tablet have no app. Android says that it is Linux, and an iPad
   that it is a Mac. */
function system({userAgent, maxTouchPoints}) {
  const [name] = userAgent.match(/iPhone|Mac|Windows|Linux(?!; Android)/) ?? []
  return name === 'iPhone' || name === 'Mac' && maxTouchPoints > 1 ? undefined : name
}

/* The visitor's own system is chosen, and the button at the top gives its file.
   Some browsers also tell the processor. The others get the common one. */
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
  add('Copy', async button => {
    await navigator.clipboard.writeText(text())
    button.textContent = 'Copied'
    setTimeout(() => { button.textContent = 'Copy' }, 1600)
  })
  // On a phone, an agent is one more app that takes a text.
  if ('send' in box.dataset && navigator.share && navigator.maxTouchPoints) add('Send', () => navigator.share({text: text()}).catch(() => {}))
}
