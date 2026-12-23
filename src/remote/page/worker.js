// A push wakes this while the page is closed. It carries nothing, so what is
// shown comes from the person's own computer.
const tag = 'inbox'
async function ask(path, body) {
  const kept = await (await caches.open('spool')).match('/device')
  const reply = await fetch('/api/' + path, {
    method: body ? 'POST' : 'GET', cache: 'no-store', signal: AbortSignal.timeout?.(15000),
    headers: { authorization: 'Bearer ' + await kept.text(), ...(body && { 'content-type': 'application/json' }) },
    body: body && JSON.stringify(body),
  })
  if (!reply.ok) throw Error(reply.status)
  return reply.json()
}
/** A browser takes the permission away from a page that shows nothing. */
async function show() {
  // Without the private network there is no way to ask what it is.
  let notice = { title: 'Something needs you', body: 'Open Spool to see it.' }
  try { notice = await ask('notice') } catch {}
  const { title, body, count, ids, answer } = notice
  // Not every browser has it, and one may refuse it.
  Promise.resolve(navigator.setAppBadge?.(count)).catch(() => {})
  await registration.showNotification(title, { body, tag, renotify: true, icon: '/icon.png', data: ids,
    actions: answer ? [{ action: answer.id, title: answer.label }] : [] })
}
async function open() {
  const [page] = await clients.matchAll({ type: 'window' })
  await (page ? page.focus() : clients.openWindow('/'))
}
self.onpush = e => e.waitUntil(show())
self.onnotificationclick = e => {
  e.notification.close()
  // The page says why an answer did not work.
  e.waitUntil(e.action ? ask('inbox', { id: e.notification.data, answer: e.action }).catch(open) : open())
}
