/** Browser-only pilot. No public function imports this entry point or reads these settings. */
import { handler as account } from '../api/account.mjs'
import { handler as callback } from '../api/auth/callback.mjs'
import { handler as github } from '../api/auth/github.mjs'
import { handler as session } from '../api/auth/session.mjs'
import { handler as signout } from '../api/auth/signout.mjs'
import { fail, origin as publicSite, secretOk } from './cloud.mjs'

const routes = new Map([
  ['/api/auth/github', github], ['/api/auth/callback', callback], ['/api/auth/session', session],
  ['/api/account', account], ['/api/auth/signout', signout],
])
const unavailable = () => fail('Sign-in is unavailable', 503)
const positive = value => typeof value === 'string' && /^[1-9]\d*$/.test(value) && Number.isSafeInteger(Number(value))
const credential = value => typeof value === 'string' && /^[!-~]+$/.test(value)

function separateOrigin(value) {
  const url = new URL(value)
  const host = url.hostname.replace(/\.$/, '')
  const live = new URL(publicSite).hostname
  return url.protocol === 'https:' && url.origin === value && !host.includes('*')
    && ![live, 'www.' + live, 'spool.ashlr.ai'].includes(host)
}

/** The separate staging server must inject its own store, OAuth client and session secret.
 * Supply one exact HTTPS origin, one decimal GitHub ID and an exclusive expiry in Unix seconds.
 * Keep the server isolated from production and from lease, payment and device services. */
export function staging({ env = {}, store, fetcher, now = Date.now } = {}) {
  return async request => {
    try {
      const { SPOOL_STAGING_ORIGIN: origin, SPOOL_STAGING_GITHUB_ID: id, SPOOL_STAGING_UNTIL: until } = env
      const { GITHUB_CLIENT_ID, GITHUB_CLIENT_SECRET, SESSION_SECRET } = env
      if (!store || typeof fetcher !== 'function' || env.VERCEL_ENV === 'production'
        || !secretOk(SESSION_SECRET) || !credential(GITHUB_CLIENT_ID) || !credential(GITHUB_CLIENT_SECRET)
        || !separateOrigin(origin) || !positive(id) || !positive(until) || until.length > 10) return unavailable()
      // Read again after asynchronous work. Withdrawal also ends access through an existing cookie.
      const active = () => env.SPOOL_STAGING_GITHUB_ID === id && env.VERCEL_ENV !== 'production'
        && env.SPOOL_STAGING_ORIGIN === origin && env.SPOOL_STAGING_UNTIL === until && now() < Number(until) * 1000
      const admits = githubId => githubId === id && active()
      if (!active()) return unavailable()
      const url = new URL(request.url)
      const handler = routes.get(url.pathname)
      if (url.origin !== origin || !handler) return fail('Not found', 404)
      if (request.headers.has('authorization')) return fail('signed_out', 401)
      // Every browser session resolves its owner through userById, before reading any account data.
      const scoped = Object.create(store)
      scoped.userById = async userId => {
        const user = await store.userById(userId)
        return user && user.user_id === userId && admits(user.github_id) ? user : null
      }
      const response = await handler({
        env: { GITHUB_CLIENT_ID, GITHUB_CLIENT_SECRET, SESSION_SECRET }, store: scoped, fetcher, now,
        staging: { origin, admits, until: Number(until) },
      })(request)
      return active() ? response : unavailable()
    } catch {
      return unavailable()
    }
  }
}
