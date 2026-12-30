import {createHash, randomBytes} from 'node:crypto'
import {openStore} from '../../lib/store.mjs'
import {sha256} from '../../lib/cloud.mjs'

const store = {
  logins: new Map(),
  tokens: new Map(),
  sessions: new Map([['sess_test', {id: 'usr_test', login: 'octocat', name: 'The Octocat'}]]),
  factories: new Map(),
  leases: new Map(),
  beats: new Map(),
  checkpoints: new Map(),
}

export function reset() {
  store.logins.clear()
  store.tokens.clear()
  store.factories.clear()
  store.leases.clear()
  store.beats.clear()
  store.checkpoints.clear()
}

export function memory() {
  return store
}

export function hash(value) {
  return createHash('sha256').update(value).digest('hex')
}

export function json(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store'},
  })
}

export async function bodyOf(request) {
  if (request.method === 'GET') return {}
  try {
    return await request.json()
  } catch {
    return {}
  }
}

function live() {
  return process.env.VERCEL === '1' && Boolean(process.env.DATABASE_URL && process.env.SESSION_SECRET)
}

async function db() {
  const opened = openStore()
  if (!opened) return null
  await opened.ready()
  return opened
}

export async function bearer(request) {
  const header = request.headers.get('authorization') ?? ''
  const token = header.startsWith('Bearer ') ? header.slice(7) : ''
  if (!token) return undefined
  if (!live()) return store.tokens.get(hash(token))
  const opened = await db()
  const row = opened ? await opened.installationByToken(sha256(token)) : null
  if (!row) return undefined
  const user = await opened.userById(row.user_id)
  return user ? {user: {id: user.user_id, login: user.login, name: user.name}, installation: row.installation_id} : undefined
}

export async function session(request) {
  const cookie = request.headers.get('cookie') ?? ''
  const match = cookie.match(/(?:^|;\s*)spool_session=([^;]+)/)
  if (!match) return undefined
  if (!live()) return store.sessions.get(match[1])
  const opened = await db()
  const row = opened ? await opened.sessionByHash(sha256(match[1]), Date.now()) : null
  if (!row) return undefined
  const user = await opened.userById(row.user_id)
  return user ? {id: user.user_id, login: user.login, name: user.name} : undefined
}

function code() {
  return randomBytes(4).toString('hex')
}

async function limited(bucket) {
  if (!live()) return false
  const opened = await db()
  const ip = requestIp()
  const count = await opened.hitLimit(bucket + ':' + ip, Math.floor(Date.now() / 60000) * 60000)
  return count > 20
}
function requestIp() {
  return 'cloud'
}

export async function handler(request) {
  const path = new URL(request.url).pathname
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  if (path === '/api/cloud/device') {
    if (await limited('cloud-device')) return json({error: 'slow_down'}, 429)
    if (live()) {
      const opened = await db()
      const device_code = randomBytes(16).toString('hex')
      const user_code = code().slice(0, 8)
      await opened.createDevice({
        device_hash: sha256(device_code), user_code, status: 'pending',
        expires_at: Math.floor(Date.now() / 1000) + 600,
      })
      return json({
        device_code, user_code,
        verification_uri: 'https://spoolsf.com/cloud/device',
        interval: 5,
      })
    }
    const device_code = code() + code()
    const user_code = code().slice(0, 8)
    store.logins.set(device_code, {user_code, status: 'pending', user: null, token: null})
    return json({
      device_code,
      user_code,
      verification_uri: 'https://spoolsf.com/cloud/device',
      interval: 5,
    })
  }
  const body = await bodyOf(request)
  if (path === '/api/cloud/device/confirm') {
    const user = await session(request)
    if (!user) return json({error: 'signed_out'}, 401)
    if (live()) {
      const opened = await db()
      const login = body.user_code ? await opened.deviceByUserCode(String(body.user_code), Date.now()) : null
      if (!login) return json({error: 'unknown_code'}, 404)
      const ok = await opened.approveDevice(login.device_hash, user.id)
      return ok ? json({ok: true}) : json({error: 'unknown_code'}, 404)
    }
    const login = [...store.logins.values()].find(row => row.user_code === body.user_code)
    if (!login) return json({error: 'unknown_code'}, 404)
    login.status = 'confirmed'
    login.user = user
    return json({ok: true})
  }
  if (path === '/api/cloud/device/token') {
    if (live()) {
      const opened = await db()
      const login = body.device_code ? await opened.deviceByHash(sha256(body.device_code), Date.now()) : null
      if (!login) return json({error: 'expired'}, 400)
      if (login.status !== 'approved' && login.status !== 'consumed') return json({error: 'authorization_pending'}, 400)
      if (!login.user_id) return json({error: 'expired'}, 400)
      const device_token = randomBytes(16).toString('hex')
      await opened.saveInstallation({
        user_id: login.user_id, installation_id: body.device_code, token_hash: sha256(device_token),
      })
      if (login.status === 'approved') await opened.consumeDevice(login.device_hash)
      return json({device_token})
    }
    const login = store.logins.get(body.device_code)
    if (!login) return json({error: 'expired'}, 400)
    if (login.status !== 'confirmed') return json({error: 'authorization_pending'}, 400)
    if (!login.token) {
      login.token = randomBytes(16).toString('hex')
      store.tokens.set(hash(login.token), {user: login.user, installation: body.device_code})
    }
    return json({device_token: login.token})
  }
  return json({error: 'not_found'}, 404)
}

export const POST = handler
