const $ = id => document.getElementById(id)
const status = text => { const node = $('account-status'); if (node) node.textContent = text }
const params = new URLSearchParams(location.search)

async function api(path, options = {}) {
  const response = await fetch(path, { credentials: 'same-origin', cache: 'no-store', ...options })
  const body = await response.json().catch(() => ({}))
  return { response, body }
}

function show(id, on) { const node = $(id); if (node) node.hidden = !on }

/** Who is signed in. `signedOut` tells nobody from an account that cannot be read right now. */
async function loadAccount() {
  const { response, body } = await api('/api/account')
  if (response.status === 401) {
    show('account-guest', true); show('account-user', false)
    if (params.get('error') === 'csrf') status('Sign-in was refused. Try again.')
    else if (params.get('error')) status('Sign-in did not finish. Try again.')
    return { signedOut: true }
  }
  if (!response.ok) { status(body.error || 'Account is unavailable.'); return {} }
  show('account-guest', false); show('account-user', true)
  // A page that only takes a code has no place for the rest.
  if ($('account-user')) fill(body)
  return { account: body }
}

function fill(body) {
  $('account-login').textContent = body.user.login
  $('account-plan').textContent = body.plan.name ? `${body.plan.name} (${body.plan.status})` : body.plan.status
  const factories = $('account-factories')
  factories.replaceChildren()
  if (!body.factories.length) factories.append(Object.assign(document.createElement('li'), { textContent: 'None linked yet.' }))
  for (const factory of body.factories) factories.append(Object.assign(document.createElement('li'), { textContent: factory.name }))
  const upgrades = $('account-upgrade')
  upgrades.replaceChildren()
  function addButton(label, onClick) {
    const button = document.createElement('button')
    button.className = 'button'
    button.type = 'button'
    button.textContent = label
    button.addEventListener('click', onClick)
    upgrades.append(button)
  }
  // Whoever has a plan changes it where they pay for it. A second one would bill for both.
  if (body.plan.subscribed) {
    addButton('Manage billing', () => portal(body.csrf))
  } else {
    for (const plan of body.plans) {
      if (!plan.paid) continue
      const label = 'Upgrade to ' + plan.name
      addButton(label, () => checkout(body.csrf, plan.id))
      if (plan.checkout_available?.year === true) {
        addButton(`${label} yearly (${plan.annual})`, () => checkout(body.csrf, plan.id, 'year'))
      }
    }
  }
  $('account-signout').onclick = () => signOut(body.csrf)
}

async function checkout(csrf, plan, interval) {
  status('Opening checkout…')
  const { response, body } = await api('/api/billing/checkout', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify({ plan, csrf, interval }),
  })
  if (response.ok && body.url) location.assign(body.url)
  else status(body.error || 'Checkout is unavailable.')
}

async function portal(csrf) {
  const { response, body } = await api('/api/billing/portal', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify({ csrf }),
  })
  if (response.ok && body.url) location.assign(body.url)
  else status(body.error || 'Billing is unavailable.')
}

async function signOut(csrf) {
  await api('/api/auth/signout', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify({ csrf }),
  })
  location.assign('/account')
}

const REFUSED = {
  unknown_code: 'That code is not waiting. It lives for ten minutes. Run spool cloud login again for a new one.',
  slow_down: 'Too many tries. Wait a minute, then try again.',
  signed_out: 'You are not signed in any more. Load this page again.',
  unavailable: 'The accounts are out of reach right now. Try again in a minute.',
}

async function approve(csrf) {
  const code = $('device-code').value.trim()
  const cloud = location.pathname === '/cloud/device'
  const { response, body } = await api(cloud ? '/api/cloud/device/confirm' : '/api/auth/device/approve', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify(cloud ? { user_code: code } : { user_code: code.toUpperCase(), csrf }),
  })
  status(response.ok ? 'The command line can finish signing in.' : (REFUSED[body.error] || body.error || 'That code is not waiting'))
}

if (location.origin === 'https://spoolsf.com') {
  if ($('account-page')) loadAccount()
  if ($('device-page')) {
    const code = params.get('user_code')
    if (code) $('device-code').value = code
    loadAccount().then(({ account, signedOut }) => {
      if (signedOut) {
        $('device-signin').hidden = false
        $('device-signin').querySelector('a').href = '/api/auth/github?next=' + encodeURIComponent(location.pathname)
      }
      if (!account) return
      $('device-form').hidden = false
      $('device-form').onsubmit = event => { event.preventDefault(); approve(account.csrf) }
    })
  }
}
