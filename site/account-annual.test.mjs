import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { setImmediate } from 'node:timers/promises'

const html = readFileSync(new URL('./account.html', import.meta.url), 'utf8')
const script = new Function('document', 'location', 'fetch', readFileSync(new URL('./account.js', import.meta.url), 'utf8'))
const checkoutUrl = 'https://checkout.example/session'
const yearlyLabel = 'Upgrade to Pro yearly ($290 a year)'

async function openAccount({ subscribed = false, checkout = () => Response.json({ url: checkoutUrl }) } = {}) {
  const element = () => ({
    kids: [], on: {},
    append(...kids) { this.kids.push(...kids) },
    replaceChildren(...kids) { this.kids = kids },
    addEventListener(what, act) { this.on[what] = act },
  })
  const nodes = new Map([...html.matchAll(/\bid="([^"]+)"/g)].map(([, id]) => [id, element()]))
  const document = { getElementById: id => nodes.get(id) ?? null, createElement: element }
  const requests = [], redirects = []
  const location = { origin: 'https://spoolsf.com', pathname: '/account', search: '', assign: url => redirects.push(url) }
  script(document, location, async (path, options) => {
    if (path === '/api/account') return Response.json({
      user: { login: 'someone' }, csrf: 'c', factories: [], plan: { status: 'active', subscribed },
      plans: [
        { id: 'local', name: 'Local', paid: false },
        { id: 'pro', name: 'Pro', paid: true, annual: '$290 a year', checkout_available: { month: true, year: true } },
        { id: 'team', name: 'Team', paid: true, checkout_available: { month: true, year: false } },
      ],
    })
    if (path === '/api/cloud/resources') return Response.json({ resources: [] })
    if (path.startsWith('/api/billing/usage')) return Response.json({}, { status: 503 })
    assert.equal(path, '/api/billing/checkout')
    assert.equal(options.method, 'POST')
    assert.equal(options.headers['X-CSRF-Token'], 'c')
    requests.push(JSON.parse(options.body))
    return checkout()
  })
  // Let the initial account request finish before inspecting the buttons.
  await setImmediate()
  return { buttons: nodes.get('account-upgrade').kids, status: nodes.get('account-status'), requests, redirects }
}

test('only plans available yearly offer a second checkout on /account', async () => {
  const { buttons, requests, redirects } = await openAccount()
  assert.deepEqual(buttons.map(button => button.textContent), ['Upgrade to Pro', yearlyLabel, 'Upgrade to Team'])
  assert.deepEqual(requests, [])
  const [monthly, yearly] = buttons
  await yearly.on.click()
  assert.deepEqual(requests, [{ plan: 'pro', csrf: 'c', interval: 'year' }])
  assert.deepEqual(redirects, [checkoutUrl])
  await monthly.on.click()
  assert.deepEqual(requests, [{ plan: 'pro', csrf: 'c', interval: 'year' }, { plan: 'pro', csrf: 'c' }])
  assert.deepEqual(redirects, [checkoutUrl, checkoutUrl])
})

test('a failed yearly checkout shows the error and stays on the account page', async () => {
  const checkout = () => Response.json({ error: 'Try again later.' }, { status: 503 })
  const { buttons, status, redirects } = await openAccount({ checkout })
  const yearly = buttons.find(button => button.textContent === yearlyLabel)
  assert.ok(yearly)
  await yearly.on.click()
  assert.equal(status.textContent, 'Try again later.')
  assert.deepEqual(redirects, [])
})

test('subscribers can only manage billing even when yearly checkout is available', async () => {
  const { buttons, requests } = await openAccount({ subscribed: true })
  assert.deepEqual(buttons.map(button => button.textContent), ['Manage billing'])
  assert.deepEqual(requests, [])
})

test('each word that a checkout is refused with is a sentence on the page', async () => {
  const code = readFileSync(new URL('./api/billing/checkout.mjs', import.meta.url), 'utf8')
  const words = new Set([...code.matchAll(/(?:fail\(|error: )'([^']+)'/g)].map(([, word]) => word))
  assert.ok(words.has('plan_factory_limit') && words.has('checkout_request_conflict'), [...words].join())
  for (const error of words) {
    const checkout = () => Response.json({ error, limit: 5, linked: 6, suggestion: 'team' }, { status: 409 })
    const { buttons, status } = await openAccount({ checkout })
    await buttons[0].on.click()
    assert.match(status.textContent, /^[A-Z][^_]*\w\.$/, error)
  }
})
