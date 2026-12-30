const $ = id => document.getElementById(id)
const status = text => { const node = $('account-status'); if (node) node.textContent = text }
const params = new URLSearchParams(location.search)

async function api(path, options = {}) {
  const response = await fetch(path, { credentials: 'same-origin', cache: 'no-store', ...options })
  const body = await response.json().catch(() => ({}))
  return { response, body }
}

function show(id, on) { const node = $(id); if (node) node.hidden = !on }

async function loadAccount() {
  const { response, body } = await api('/api/account')
  if (response.status === 401) {
    show('account-guest', true); show('account-user', false)
    if (params.get('error') === 'csrf') status('Sign-in was refused. Try again.')
    else if (params.get('error')) status('Sign-in did not finish. Try again.')
    return null
  }
  if (!response.ok) { status(body.error || 'Account is unavailable.'); return null }
  show('account-guest', false); show('account-user', true)
  $('account-login').textContent = body.user.login
  $('account-plan').textContent = body.plan.name ? `${body.plan.name} (${body.plan.status})` : body.plan.status
  const factories = $('account-factories')
  factories.replaceChildren()
  if (!body.factories.length) factories.append(Object.assign(document.createElement('li'), { textContent: 'None linked yet.' }))
  for (const factory of body.factories) factories.append(Object.assign(document.createElement('li'), { textContent: factory.name }))
  const upgrades = $('account-upgrade')
  upgrades.replaceChildren()
  // Whoever has a plan changes it where they pay for it. A second one would bill for both.
  const has = body.plan.status !== 'canceled' && body.plans.some(plan => plan.paid && plan.id === body.plan.id)
  for (const plan of body.plans.filter(plan => plan.paid && !has)) {
    const button = document.createElement('button')
    button.className = 'button'
    button.type = 'button'
    button.textContent = 'Upgrade to ' + plan.name
    button.addEventListener('click', () => checkout(body.csrf, plan.id))
    upgrades.append(button)
  }
  if (has) {
    const manage = document.createElement('button')
    manage.className = 'button'
    manage.type = 'button'
    manage.textContent = 'Manage billing'
    manage.addEventListener('click', () => portal(body.csrf))
    upgrades.append(manage)
  }
  $('account-signout').onclick = () => signOut(body.csrf)
  return body
}

async function checkout(csrf, plan) {
  status('Opening checkout…')
  const { response, body } = await api('/api/billing/checkout', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify({ plan, csrf }),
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

async function approve(csrf) {
  const code = $('device-code').value.trim()
  const cloud = location.pathname === '/cloud/device'
  const { response, body } = await api(cloud ? '/api/cloud/device/confirm' : '/api/auth/device/approve', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify(cloud ? { user_code: code } : { user_code: code.toUpperCase(), csrf }),
  })
  status(response.ok ? 'The command line can finish signing in.' : (body.error || 'That code is not waiting'))
}

if (location.origin === 'https://spoolsf.com') {
  if ($('account-page')) loadAccount()
  if ($('device-page')) {
    const code = params.get('user_code')
    if (code) $('device-code').value = code
    loadAccount().then(account => {
      if (!account) {
        $('device-signin').hidden = false
      $('device-signin').querySelector('a').href = '/api/auth/github?next=' + encodeURIComponent(location.pathname)
        return
      }
      $('device-form').hidden = false
      $('device-form').onsubmit = event => { event.preventDefault(); approve(account.csrf) }
    })
  }
}
