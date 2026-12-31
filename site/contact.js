const one = (s, el = document) => el.querySelector(s)
/* Send an inquiry only after the visitor submits. Keep one key for the same retry. */
const contact = one('#enterprise-form')
if (contact && typeof globalThis.crypto?.randomUUID === 'function' && typeof fetch === 'function' && typeof AbortController === 'function') {
  const fields = ['email', 'name', 'team', 'message', 'website'].map(key => [key, one('#enterprise-' + key, contact)])
  const message = one('#enterprise-message', contact), status = one('#enterprise-status', contact)
  const button = one('button[type="submit"]', contact)
  const topics = new URLSearchParams(location.search).getAll('topic')
  if (topics.length === 1 && topics[0] === 'spool-cloud') {
    // Only a fixed intent is accepted. Never reflect query text into the form.
    one('#contact-title').textContent = 'Spool Cloud private beta'
    one('#contact .lede').textContent = 'Tell us about your software factory and what you would like to run in the cloud. Our team can follow up about the private beta.'
    if (!message.value) message.value = 'I’m interested in the Spool Cloud private beta. I’d like to run: '
  }
  let attempt, pending = false
  message.addEventListener('input', () => message.setCustomValidity(''))
  contact.addEventListener('submit', async event => {
    event.preventDefault()
    if (pending) return
    const payload = Object.fromEntries(fields.map(([key, field]) => [key, field.value.trim()]))
    if (!payload.message || payload.message.length > 600) {
      message.setCustomValidity('Please enter a short inquiry of up to 600 characters.')
      message.reportValidity()
      return
    }
    if (!contact.reportValidity()) return
    const fingerprint = JSON.stringify(payload)
    if (!attempt || attempt.fingerprint !== fingerprint)
      attempt = { fingerprint, key: crypto.randomUUID() }
    pending = true
    for (const [, field] of fields) field.disabled = true
    button.disabled = true
    button.textContent = 'Sending…'
    status.textContent = 'Sending your inquiry…'
    const controller = new AbortController()
    const timeout = setTimeout(() => controller.abort(), 20000)
    try {
      const response = await fetch('/api/contact', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin', cache: 'no-store', redirect: 'error',
        signal: controller.signal,
        body: JSON.stringify({ ...payload, idempotencyKey: attempt.key })
      })
      // It has looked and kept nothing, so to send the same again would not help.
      if (response.status === 400) {
        status.textContent = 'This was not taken. Look at your email address, such as you@example.com, and send it again. Nothing was saved.'
        return
      }
      if (response.status === 429) {
        status.textContent = 'You have sent several inquiries just now. Your text is still here. Send it again in a few minutes.'
        return
      }
      if (!response.ok) throw new Error('No receipt')
      const receipt = await response.json()
      if (receipt?.success !== true || receipt.stored !== true ||
          typeof receipt.notified !== 'boolean' || typeof receipt.replayed !== 'boolean' ||
          Object.keys(receipt).length !== 5 ||
          typeof receipt.submissionId !== 'string' || !/^CNT-[0-9A-F]{8}$/.test(receipt.submissionId) ||
          response.status !== (receipt.replayed ? 200 : 201)) throw new Error('No receipt')
      contact.reset()
      attempt = undefined
      status.textContent = 'Your inquiry was received. Reference: ' + receipt.submissionId +
        (receipt.notified ? '' : '. Email notification could not be confirmed, but your inquiry is saved.')
    } catch {
      status.textContent = 'Receipt could not be confirmed. Your text is still here. Try again or email support@ashlr.ai directly.'
    } finally {
      clearTimeout(timeout)
      pending = false
      for (const [, field] of fields) field.disabled = false
      button.disabled = false
      button.textContent = 'Send inquiry'
    }
  })
  contact.hidden = false
}
