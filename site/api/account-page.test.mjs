/** The pages of an account with their own script and the functions behind them, from a click to the answer. */
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { sha256 } from '../lib/cloud.mjs'
import { memoryStore } from '../lib/store.mjs'
import { handler as account } from './account.mjs'
import { handler as approve } from './auth/device/approve.mjs'
import { handler as start } from './auth/device/start.mjs'
import { handler as device } from './cloud/device.mjs'
import { useStore } from './cloud/state.mjs'

const origin = 'https://spoolsf.com', secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = { SESSION_SECRET: secret, SPOOL_TEST_STORE: 'memory' }
const pricing = { defaultPlan: 'free', plans: [{ id: 'free', name: 'Free', quotas: { factories: 1 } }] }
const script = new (Object.getPrototypeOf(async function () {}).constructor)('document', 'location', 'fetch', readFileSync(new URL('../account.js', import.meta.url), 'utf8'))

/** A site with one person. */
async function world({ signedIn = true, broken = false } = {}) {
  process.env.SESSION_SECRET = secret
  const store = memoryStore()
  useStore(store)
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'octocat', name: 'Octo' })
  await store.createSession({ session_hash: sha256('cookie'), user_id: 'u1', expires_at: Math.floor(Date.now() / 1000) + 600 })
  if (broken) store.ready = async () => { throw new Error('no database') }
  const options = { env, store, pricing }
  const functions = {
    '/api/account': account(options), '/api/auth/device/approve': approve(options), '/api/auth/device/start': start(options),
    '/api/cloud/device': device, '/api/cloud/device/confirm': device, '/api/cloud/device/token': device,
  }
  const call = (path, { headers = {}, ...rest } = {}) => functions[path](new Request(origin + path, {
    headers: { 'x-vercel-forwarded-for': '203.0.113.8', ...(rest.method ? { origin } : {}), ...(signedIn ? { cookie: 'spool_session=cookie' } : {}), ...headers },
    ...(rest.method ? { method: rest.method, body: rest.body } : {}),
  }))
  return { store, post: async (path, body = {}) => (await call(path, { method: 'POST', body: JSON.stringify(body) })).json(), call }
}

/** The page as its script sees it. It has the elements of its file, and no others. */
async function open(path, call) {
  const html = readFileSync(new URL(`..${path.replace(/\/(?=[^/]+$)/, (slash, at) => at ? '-' : slash)}.html`, import.meta.url), 'utf8')
  const element = (tag = '') => ({
    hidden: / hidden\b/.test(tag), textContent: '', value: '', href: '', kids: [], on: {},
    append(...kids) { this.kids.push(...kids) }, replaceChildren(...kids) { this.kids = kids },
    addEventListener(what, act) { this.on[what] = act }, querySelector() { return this.link ??= element() },
  })
  const nodes = new Map([...html.matchAll(/<[^>]*\bid="([^"]+)"[^>]*>/g)].map(([tag, id]) => [id, element(tag)]))
  const document = { getElementById: id => nodes.get(id) ?? null, createElement: () => element() }
  await script(document, { origin, pathname: path, search: '' }, call)
  // The script starts its first question and does not wait for it.
  await new Promise(done => setTimeout(done, 20))
  return {
    $: id => nodes.get(id),
    async press(code) {
      nodes.get('device-code').value = code
      nodes.get('device-form').onsubmit({ preventDefault() {} })
      await new Promise(done => setTimeout(done, 20))
      return nodes.get('account-status').textContent
    },
  }
}

for (const [path, begin, codes] of [
  ['/cloud/device', '/api/cloud/device', '/api/cloud/device/token'],
  ['/account/device', '/api/auth/device/start'],
]) {
  test(`whoever is signed in allows a computer on ${path}`, async () => {
    const { store, post, call } = await world()
    const login = await post(begin)
    const page = await open(path, call)
    assert.equal(page.$('device-form').hidden, false)
    assert.equal(page.$('device-signin').hidden, true)
    // A code of nobody first.
    assert.match(await page.press('00000000'), /^That code is not waiting/)
    assert.equal((await store.deviceByHash(sha256(login.device_code), Date.now())).status, 'pending')
    assert.equal(await page.press(` ${login.user_code} `), 'The command line can finish signing in.')
    assert.equal((await store.deviceByHash(sha256(login.device_code), Date.now())).status, 'approved')
    if (codes) assert.ok((await post(codes, { device_code: login.device_code })).device_token)
  })

  test(`whoever is not signed in can do so on ${path} and comes back`, async () => {
    const page = await open(path, (await world({ signedIn: false })).call)
    assert.equal(page.$('device-form').hidden, true)
    assert.equal(page.$('device-signin').hidden, false)
    assert.equal(page.$('device-signin').link.href, '/api/auth/github?next=' + encodeURIComponent(path))
  })

  test(`${path} asks nobody to sign in while the accounts are out of reach`, async () => {
    const page = await open(path, (await world({ broken: true })).call)
    assert.equal(page.$('device-form').hidden, true)
    assert.equal(page.$('device-signin').hidden, true)
    assert.equal(page.$('account-status').textContent, 'Sign-in is unavailable')
  })
}

test('a code is tried ten times a minute, and then the page says to wait', async () => {
  const page = await open('/cloud/device', (await world()).call)
  let said
  for (let n = 0; n < 11; n++) said = await page.press('00000000')
  assert.match(said, /^Too many tries/)
})

test('the account page shows who is signed in', async () => {
  const { store, call } = await world()
  await store.addFactory({ user_id: 'u1', factory_id: 'fac_1', pool_sha256: 'abc' })
  const page = await open('/account', call)
  assert.equal(page.$('account-login').textContent, 'octocat')
  assert.equal(page.$('account-user').hidden, false)
  assert.equal(page.$('account-guest').hidden, true)
  assert.deepEqual(page.$('account-factories').kids.map(kid => kid.textContent), ['fac_1'])
})
