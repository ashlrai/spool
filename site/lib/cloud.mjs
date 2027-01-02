/** Shared request checks, cookies and crypto for Spool Cloud handlers. */
import { createCipheriv, createDecipheriv, createHash, createHmac, randomBytes, timingSafeEqual } from 'node:crypto'
import { isIP } from 'node:net'

export const origin = 'https://spoolsf.com'
export const sessionCookie = 'spool_session'
export const oauthCookie = 'spool_oauth'
const jsonType = value => /^application\/json(?:\s*;\s*charset\s*=\s*utf-8)?$/i.test(value ?? '')

export const json = (body, status = 200, extra = {}) => new Response(JSON.stringify(body), {
  status,
  headers: {
    'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store',
    'Vercel-CDN-Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff',
    'Cross-Origin-Resource-Policy': 'same-origin', ...extra,
  },
})
export const redirect = (to, extra = {}) => new Response(null, {
  status: 303, headers: { Location: to, 'Cache-Control': 'no-store', ...extra },
})
export const fail = (error, status, extra) => json({ error }, status, extra)

export function secretOk(value) {
  return typeof value === 'string' && value.length >= 32 && !/[\s\x00-\x1f\x7f]/.test(value)
}
export function hostOk(request, path, expected = origin) {
  const url = new URL(request.url)
  return url.origin === expected && url.pathname === path
}
export function originOk(request) {
  return request.headers.get('origin') === origin
}
export function cookie(request, name) {
  const raw = request.headers.get('cookie')
  if (!raw) return null
  for (const part of raw.split(';')) {
    const [key, ...rest] = part.trim().split('=')
    if (key === name) return rest.join('=')
  }
  return null
}
export function setCookie(name, value, maxAge) {
  return `${name}=${value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=${maxAge}`
}
export function clearCookie(name) {
  return `${name}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0`
}
export function randomToken(bytes = 32) {
  return randomBytes(bytes).toString('base64url')
}
export function sha256(text) {
  return createHash('sha256').update(text).digest('hex')
}
/** How the store knows the code of a sign-in. Both ways to sign in keep theirs in one table, so
 *  each hashes its own name with it, and a yes to one never gives the key of the other. */
export const codeHash = (way, code) => sha256(way + ':' + code)
export function hmac(secret, text) {
  return createHmac('sha256', secret).update(text).digest('hex')
}
export function equal(a, b) {
  const left = Buffer.from(String(a)), right = Buffer.from(String(b))
  return left.length === right.length && timingSafeEqual(left, right)
}
export function seal(secret, value) {
  const key = createHash('sha256').update(secret).digest()
  const iv = randomBytes(12)
  const cipher = createCipheriv('aes-256-gcm', key, iv)
  const body = Buffer.concat([cipher.update(JSON.stringify(value), 'utf8'), cipher.final()])
  return Buffer.concat([iv, cipher.getAuthTag(), body]).toString('base64url')
}
export function open(secret, token) {
  try {
    const raw = Buffer.from(token, 'base64url')
    if (raw.length < 29) return null
    const key = createHash('sha256').update(secret).digest()
    const decipher = createDecipheriv('aes-256-gcm', key, raw.subarray(0, 12))
    decipher.setAuthTag(raw.subarray(12, 28))
    return JSON.parse(Buffer.concat([decipher.update(raw.subarray(28)), decipher.final()]).toString('utf8'))
  } catch { return null }
}
/** The sign-ins that this browser began and that have not come back, the newest first. */
export function signIns(secret, sealed) {
  const saved = sealed ? open(secret, sealed) : null
  const all = [saved, ...(Array.isArray(saved?.earlier) ? saved.earlier : [])]
  return all.filter(one => typeof one?.state === 'string').map(({ state, verifier }) => ({ state, verifier }))
}
export function clientIp(request) {
  const raw = request.headers.get('x-vercel-forwarded-for')
  if (!raw || raw !== raw.trim() || !isIP(raw)) return null
  if (isIP(raw) === 4) return raw
  const ip = new URL('http://[' + raw + ']').hostname.slice(1, -1)
  const mapped = /^::ffff:([a-f0-9]{1,4}):([a-f0-9]{1,4})$/.exec(ip)
  if (mapped) {
    const a = parseInt(mapped[1], 16), b = parseInt(mapped[2], 16)
    return [a >> 8, a & 255, b >> 8, b & 255].join('.')
  }
  return ip
}
async function readBody(request, max, decoder) {
  const length = request.headers.get('content-length')
  if (length !== null && (!/^\d+$/.test(length) || Number(length) > max)) return { error: 413 }
  if (!request.body) return { value: '' }
  const reader = request.body.getReader()
  let bytes = 0, text = ''
  try {
    while (true) {
      const { done, value } = await reader.read()
      if (done) return { value: text + decoder.decode() }
      bytes += value.byteLength
      if (bytes > max) {
        // A slow or failed cancellation must not delay the 413.
        void reader.cancel().catch(() => {})
        return { error: 413 }
      }
      text += decoder.decode(value, { stream: true })
    }
  } finally { reader.releaseLock() }
}
export async function readJson(request, max = 4096) {
  if (!jsonType(request.headers.get('content-type'))) return { error: 415 }
  const body = await readBody(request, max, new TextDecoder())
  if (body.error) return body
  try {
    const value = JSON.parse(body.value)
    if (value === null || typeof value !== 'object' || Array.isArray(value)) return { error: 400 }
    return { value }
  } catch { return { error: 400 } }
}
export function readRaw(request, max = 65536) {
  // Raw text must retain a leading byte order mark.
  return readBody(request, max, new TextDecoder('utf-8', { ignoreBOM: true }))
}
export function csrfFrom(request, body) {
  return request.headers.get('x-csrf-token') || (body && typeof body.csrf === 'string' ? body.csrf : '')
}
export function bearer(request) {
  const raw = request.headers.get('authorization')
  const match = /^Bearer ([A-Za-z0-9_-]{20,})$/.exec(raw ?? '')
  return match ? match[1] : null
}
export function pkce() {
  const verifier = randomToken(32)
  const challenge = createHash('sha256').update(verifier).digest('base64url')
  return { verifier, challenge }
}
export function userCode() {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789'
  const bytes = randomBytes(8)
  const code = Array.from(bytes, b => alphabet[b % alphabet.length]).join('')
  // The other sign-in has small letters, so one with digits alone would count there, too.
  return /^\d+$/.test(code) ? userCode() : code
}
