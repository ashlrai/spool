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

export async function stripeForm(fetcher, secret, path, fields) {
  const body = new URLSearchParams()
  const pairs = []
  encode(fields, '', pairs)
  for (const [key, value] of pairs) body.append(key, value)
  const response = await fetcher('https://api.stripe.com' + path, {
    method: 'POST',
    headers: { Authorization: 'Bearer ' + secret, 'Content-Type': 'application/x-www-form-urlencoded' },
    body,
  })
  const data = await response.json().catch(() => null)
  if (!response.ok || !data || typeof data !== 'object') throw new Error('stripe')
  return data
}
