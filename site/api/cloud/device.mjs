import {createHash, randomBytes} from 'node:crypto'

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

export function bearer(request) {
  const header = request.headers.get('authorization') ?? ''
  const token = header.startsWith('Bearer ') ? header.slice(7) : ''
  return token ? store.tokens.get(hash(token)) : undefined
}

export function session(request) {
  const cookie = request.headers.get('cookie') ?? ''
  const match = cookie.match(/(?:^|;\s*)spool_session=([^;]+)/)
  return match ? store.sessions.get(match[1]) : undefined
}

function code() {
  return randomBytes(4).toString('hex')
}

export async function handler(request) {
  const path = new URL(request.url).pathname
  if (request.method !== 'POST') return json({error: 'method'}, 405)
  if (path === '/api/cloud/device') {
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
    const user = session(request)
    if (!user) return json({error: 'signed_out'}, 401)
    const login = [...store.logins.values()].find(row => row.user_code === body.user_code)
    if (!login) return json({error: 'unknown_code'}, 404)
    login.status = 'confirmed'
    login.user = user
    return json({ok: true})
  }
  if (path === '/api/cloud/device/token') {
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
