// Verify a Stripe webhook signature and remember event ids so a replay is ignored.
//
// verify(payload, header, secret, now, toleranceSeconds = 300)
//   payload: raw body string
//   header: Stripe-Signature, `t=TIMESTAMP,v1=HEX`
//   secret: webhook signing secret
//   now: unix seconds
//   Returns true, or throws. The error never includes the secret, the signature
//   or the payload.
//
// accept(eventId, store)
//   store: a Map the caller keeps
//   Returns "new" the first time and "replay" after that.

import {createHmac, timingSafeEqual} from 'node:crypto'

function refuse(message) {
  throw new Error(message)
}

function parts(header) {
  const found = {t: null, v1: []}
  for (const piece of String(header).split(',')) {
    const at = piece.indexOf('=')
    if (at < 1) continue
    const key = piece.slice(0, at).trim()
    const value = piece.slice(at + 1).trim()
    if (key === 't') found.t = value
    if (key === 'v1') found.v1.push(value)
  }
  return found
}

function same(left, right) {
  const a = Buffer.from(left)
  const b = Buffer.from(right)
  if (a.length !== b.length) return false
  return timingSafeEqual(a, b)
}

export function verify(payload, header, secret, now, toleranceSeconds = 300) {
  if (!header) refuse('missing signature')
  if (!secret) refuse('missing secret')
  const {t, v1} = parts(header)
  if (!t || v1.length === 0) refuse('missing signature')
  const stamped = Number(t)
  if (!Number.isFinite(stamped)) refuse('bad timestamp')
  if (Math.abs(Number(now) - stamped) > toleranceSeconds) refuse('timestamp outside tolerance')
  const expected = createHmac('sha256', secret).update(`${t}.${payload}`).digest('hex')
  if (!v1.some((got) => same(got, expected))) refuse('wrong signature')
  return true
}

export function accept(eventId, store) {
  if (!eventId) refuse('missing event id')
  if (store.has(eventId)) return 'replay'
  store.set(eventId, true)
  return 'new'
}
