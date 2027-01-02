/** How the command line signs in: it gets a code, a person says yes to it on the web, and then it gets its token. */
import {randomBytes} from 'node:crypto'
import {currentSession} from '../../lib/account.mjs'
import {clientIp, codeHash, hmac, originOk, sha256} from '../../lib/cloud.mjs'
import {cloudStore} from './state.mjs'

export function json(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store'},
  })
}

export async function bodyOf(request) {
  try {
    const body = request.method === 'GET' ? {} : await request.json()
    return body !== null && typeof body === 'object' ? body : {}
  } catch {
    return {}
  }
}

/** The token of a computer, as the store knows it, or null. */
export function tokenHash(request) {
  const token = /^Bearer (\S+)$/.exec(request.headers.get('authorization') ?? '')?.[1]
  return token ? sha256(token) : null
}

async function bearer(request, store) {
  const hash = tokenHash(request)
  const row = hash ? await store.installationByToken(hash) : null
  return row ? store.userById(row.user_id) : null
}

/** The person who asks in a browser, on a page of this site. */
export async function person(request, store) {
  if (!originOk(request)) return null
  return (await currentSession(request, store, Date.now(), process.env.SESSION_SECRET ?? ''))?.user ?? null
}

/** That person, or whose computer asks. */
export const whoever = async (request, store) => await bearer(request, store) ?? person(request, store)

/** A database that does not answer must not look as if somebody were signed out. */
export async function answered(work) {
  try {
    return await work()
  } catch (error) {
    // For whoever runs the site. A code names no address and no password.
    console.error('The account store does not answer:', error.code ?? 'no reason given')
    return json({error: 'unavailable'}, 503)
  }
}

/** A route for a computer that is signed in. */
export const route = (method, work) => request => answered(async () => {
  if (request.method !== method) return json({error: 'method'}, 405)
  const store = await cloudStore()
  const user = await bearer(request, store)
  if (!user) return json({error: 'signed_out'}, 401)
  return work({user, store, body: await bodyOf(request), query: new URL(request.url).searchParams})
})

/** Whether somebody asks more often in a minute than a person or a waiting command does. */
async function tooOften(store, what, who, most) {
  const minute = Math.floor(Date.now() / 60000) * 60000
  return await store.hitLimit(`cloud-${what}:${who}`, minute) > most
}

async function start(request, store) {
  if (await tooOften(store, 'device', clientIp(request), 20)) return json({error: 'slow_down'}, 429)
  const device_code = randomBytes(16).toString('hex')
  // Both sign-ins of this site keep their codes in one table, this one in small letters and the
  // other in capitals. One with digits alone would count on the page of the other, too.
  let user_code
  do user_code = randomBytes(4).toString('hex'); while (/^\d+$/.test(user_code))
  await store.createDevice({
    device_hash: codeHash('cloud', device_code), user_code, status: 'pending',
    expires_at: Math.floor(Date.now() / 1000) + 600,
  })
  return json({device_code, user_code, verification_uri: 'https://spoolsf.com/cloud/device', interval: 5})
}

async function confirm(request, store) {
  if (!originOk(request)) return json({error: 'forbidden'}, 403)
  const current = await currentSession(request, store, Date.now(), process.env.SESSION_SECRET ?? '')
  if (!current) return json({error: 'signed_out'}, 401)
  const {user_id} = current.user
  // A code is short, because a person types it. So nobody may try many.
  if (await tooOften(store, 'confirm', user_id, 10)) return json({error: 'slow_down'}, 429)
  const {user_code} = await bodyOf(request)
  const login = typeof user_code === 'string' ? await store.deviceByUserCode(user_code.trim().toLowerCase(), Date.now()) : null
  const done = login && await store.approveDevice(login.device_hash, user_id)
  return done ? json({ok: true}) : json({error: 'unknown_code'}, 404)
}

async function token(request, store) {
  if (await tooOften(store, 'token', clientIp(request), 120)) return json({error: 'slow_down'}, 429)
  const {device_code} = await bodyOf(request)
  const login = typeof device_code === 'string' ? await store.deviceByHash(codeHash('cloud', device_code), Date.now()) : null
  if (login?.status === 'pending') return json({error: 'authorization_pending'}, 400)
  // An answer can get lost, so for a minute more the code gets the same token again. That is one sign-in.
  const taken = login && (await store.consumeDevice(login.device_hash) ?? await store.deviceByHash(login.device_hash, Date.now()))
  if (!taken) return json({error: 'expired'}, 400)
  const device_token = hmac(process.env.SESSION_SECRET ?? '', 'device:' + device_code)
  await store.saveInstallation({
    user_id: taken.user_id, installation_id: login.device_hash, token_hash: sha256(device_token),
  })
  return json({device_token})
}

const steps = {'/api/cloud/device': start, '/api/cloud/device/confirm': confirm, '/api/cloud/device/token': token}

export function handler(request) {
  return answered(async () => {
    const step = steps[new URL(request.url).pathname]
    if (request.method !== 'POST') return json({error: 'method'}, 405)
    return step ? step(request, await cloudStore()) : json({error: 'not_found'}, 404)
  })
}

export const POST = handler
