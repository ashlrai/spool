/** Stripe Checkout, Customer Portal and webhook signatures, without a Stripe SDK. */
import { createHmac, timingSafeEqual } from 'node:crypto'

export function verifyStripe(payload, header, secret, now, tolerance = 300) {
  if (typeof header !== 'string' || typeof secret !== 'string' || !secret) return false
  const items = header.split(',').map(part => part.trim().split('='))
  const timestamp = items.find(([key]) => key === 't')?.[1]
  const signatures = items.filter(([key]) => key === 'v1').map(([, value]) => value)
  if (!/^\d+$/.test(timestamp ?? '') || !signatures.length) return false
  if (Math.abs(now / 1000 - Number(timestamp)) > tolerance) return false
  const expected = createHmac('sha256', secret).update(`${timestamp}.${payload}`).digest('hex')
  const want = Buffer.from(expected, 'hex')
  return signatures.some(signature => {
    try {
      const got = Buffer.from(signature, 'hex')
      return got.length === want.length && timingSafeEqual(got, want)
    } catch { return false }
  })
}

function encode(value, prefix, into) {
  if (value === undefined || value === null) return
  if (Array.isArray(value)) value.forEach((item, i) => encode(item, `${prefix}[${i}]`, into))
  else if (typeof value === 'object') {
    for (const [key, item] of Object.entries(value)) encode(item, prefix ? `${prefix}[${key}]` : key, into)
  } else into.push([prefix, String(value)])
}

const retryable = new Set([429, 500, 502, 503, 504])

export async function stripeForm(fetcher, secret, path, fields, headers) {
  const body = new URLSearchParams()
  const pairs = []
  encode(fields, '', pairs)
  for (const [key, value] of pairs) body.append(key, value)
  const init = {
    method: 'POST',
    headers: { Authorization: 'Bearer ' + secret, 'Content-Type': 'application/x-www-form-urlencoded', ...headers },
    body,
  }
  // One deadline covers both tries, the wait between them and reading the answer.
  const controller = new AbortController()
  const ends = Date.now() + 6000
  const expired = new Promise((_, reject) => {
    controller.signal.addEventListener('abort', () => reject(new Error('stripe')), { once: true })
  })
  const timer = setTimeout(() => controller.abort(), 6000)
  const until = work => Promise.race([work, expired])
  // A dropped connection and a temporary HTTP failure share one retry.
  let canRetry = Boolean(headers?.['Idempotency-Key'])
  const retry = async (error, after = null) => {
    if (!canRetry || controller.signal.aborted) throw error
    const delay = after !== null && !Number.isNaN(Number(after)) ? Number(after) * 1000 : 250
    if (delay > 1000 || delay >= ends - Date.now()) throw error
    canRetry = false
    await until(new Promise(resolve => setTimeout(resolve, delay)))
    if (controller.signal.aborted || Date.now() >= ends) throw error
  }
  try {
    for (;;) {
      let response
      try {
        response = await until(fetcher('https://api.stripe.com' + path, { ...init, signal: controller.signal }))
      } catch (error) {
        await retry(error)
        continue
      }
      const data = await until(response.json().catch(() => null))
      if (response.ok && data && typeof data === 'object') return data
      // An Idempotency-Key reused with different parameters answers with type idempotency_error.
      const conflict = data?.error?.type === 'idempotency_error' || data?.error?.code === 'idempotency_key_in_use'
      const failed = new Error('stripe')
      if (conflict) failed.code = 'idempotency_conflict'
      if (data?.error?.code === 'resource_missing' && data.error.param === 'customer') failed.code = 'customer_missing'
      if (conflict || !retryable.has(response.status)) throw failed
      await retry(failed, response.headers.get('retry-after'))
    }
  } finally {
    clearTimeout(timer)
    controller.abort()
  }
}
