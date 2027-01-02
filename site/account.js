const $ = id => document.getElementById(id)
const status = text => { const node = $('account-status'); if (node) node.textContent = text }
const params = new URLSearchParams(location.search)
/** Somebody comes back from paying, often a moment before Stripe has told the site. Until then nobody is asked to buy. */
let confirming = params.get('checkout') === 'success'

/** No answer within 15 seconds, or half of one, is like an answer that it did not work. */
async function ask(path, options) {
  try {
    const response = await fetch(path, { credentials: 'same-origin', cache: 'no-store', signal: AbortSignal.timeout(15_000), ...options })
    return { response, body: await response.json() }
  } catch { return { response: { ok: false }, body: {} } }
}

function show(id, on) { const node = $(id); if (node) node.hidden = !on }

/** Who is signed in. `signedOut` tells nobody from an account that cannot be read right now. */
async function loadAccount() {
  const { response, body } = await ask('/api/account')
  if (response.status === 401) {
    show('account-guest', true); show('account-user', false)
    const refused = params.get('error')
    status(refused === 'csrf' ? 'Sign-in was refused. Try again.' : refused ? 'Sign-in did not finish. Try again.' : '')
    return { signedOut: true }
  }
  if (!response.ok) {
    show('account-guest', true)
    status(body.error || 'Could not read your account. Reload this page to try again.')
    return {}
  }
  status('')
  show('account-guest', false); show('account-user', true)
  // A page that only takes a code has no place for the rest.
  if ($('account-user')) {
    fill(body)
    await Promise.all([connections(body.csrf), month(body)])
  }
  return { account: body }
}

/** A button for what cannot be undone. The first press only says what it ends. */
function ending(label, warning, act) {
  const button = Object.assign(document.createElement('button'), { className: 'button', type: 'button', textContent: label })
  let sure = 0
  button.addEventListener('click', () => {
    if (Date.now() < sure) return act()
    sure = Date.now() + 20_000
    status(`${warning} Press the button again to do it.`)
  })
  return button
}

function item(list, name, button) {
  const row = node('li', name)
  row.append(' ', button)
  list.append(row)
}

const send = (path, csrf, body) => ask(path, {
  method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
  body: JSON.stringify({ ...body, csrf }),
})

/** Do it, and show what is there then. */
async function end(path, csrf, body, done) {
  const { response, body: said } = await send(path, csrf, body)
  if (response.ok) await loadAccount()
  status(response.ok ? done : REFUSED[said.error] || 'That did not work. Load this page again.')
}

const node = (kind, textContent) => Object.assign(document.createElement(kind), { textContent })
const dollars = cents => `$${(cents / 100).toFixed(2)}`
const count = units => units.toLocaleString('en-US')
const day = seconds => new Date(seconds * 1000).toLocaleString('en-US', { month: 'long', day: 'numeric', hour: 'numeric', minute: '2-digit' })

/** What the person has to know or do about paying. The answer has only the kind and the moment. */
const NOTICES = {
  payment_failed: at => `Your last payment failed. Your hosted factory stops ${at ? `on ${day(at)}` : 'soon'}, unless you pay. Press Manage billing.`,
  payment_grace_ended: () => 'Your last payment failed, so your hosted factory has stopped. Press Manage billing to pay.',
  subscription_paused: () => 'Your subscription is paused, so your hosted factory has stopped. Press Manage billing to add a way to pay.',
  payment_incomplete: () => 'Your payment is not complete yet. Press Manage billing to finish it.',
  subscription_ended: (at, sold) => `Your subscription has ended.${sold ? ' Choose a plan to go on.' : ''}`,
  period_ending: at => `This billing period ends on ${day(at)}.`,
}

/** What about paying cannot wait, or else the next step of somebody who is new. */
function notices(body) {
  const sold = body.plans.some(({ paid }) => paid), next = body.onboarding?.next
  const closed = !sold && !confirming && !body.plan.subscribed && next === 'choose_plan'
  show('account-closed', closed)
  if (confirming) return show('account-notices', false)
  const all = (body.billing_notices ?? []).flatMap(({ kind, at }) => NOTICES[kind]?.(at, sold) ?? [])
  if (!all.length && next && next !== 'complete' && !closed) all.push(body.onboarding.explanation)
  $('account-notices').replaceChildren(...all.map(text => node('li', text)))
  show('account-notices', all.length > 0)
}

const METERS = { hosted_factory_hour: ['Hosted factory', 'hours'], agent_run: ['Agent runs', 'runs'], compute_minute: ['Compute', 'minutes'] }

/** What the month costs so far, and how near the limit is. The server counts, this page only shows it. */
async function month({ plan, plans, csrf }) {
  show('account-month', false)
  if (!plans.find(({ id }) => id === plan.id)?.hosted_factory) return
  const { response, body } = await ask('/api/billing/usage?spend_cap=1')
  if (!response.ok) return
  const rows = Object.entries(METERS).map(([meter, [name, unit]]) => {
    const { used, included, overage_cents } = body.meters[meter]
    const all = included ? ` of ${count(included)}` : ''
    return [name, `${count(used)}${all} ${unit}${overage_cents ? `, ${dollars(overage_cents)} on top of the plan` : ''}`]
  })
  const { total_cents } = body.invoice_preview
  if (total_cents !== null) rows.push(['So far', dollars(total_cents)])
  if (body.projection?.total_cents != null) rows.push(['At this pace', `${dollars(body.projection.total_cents)} for the whole month`])
  const { cap_cents, remaining_cents, state } = body.spend_cap
  if (cap_cents === 0) rows.push(['Limit', `nothing on top of the plan${state === 'reached' ? ', which is used up, so nothing hosted starts any more this month' : ''}`])
  else if (cap_cents !== null) rows.push(['Limit', state === 'reached'
    ? `${dollars(cap_cents)} on top of the plan are used up, so nothing hosted starts any more this month`
    : `${dollars(cap_cents)} on top of the plan, ${dollars(remaining_cents)} left`])
  // It stops only what is hosted. An account has no other sign of a hosted factory than its hours.
  show('account-limit', cap_cents !== null && body.meters.hosted_factory_hour.used > 0)
  $('account-cap').value = `${cap_cents / 100}`
  $('account-limit').onsubmit = event => { event.preventDefault(); limit(csrf) }
  $('account-usage').replaceChildren(...rows.flatMap(([name, text]) => [node('dt', name), node('dd', text)]))
  show('account-month', true)
}

/** Set what a month may cost on top of the plan. An empty field stands for what the plan has by itself. */
function limit(csrf) {
  const typed = $('account-cap').value.trim().replace(/^\$/, '')
  if (!/^\d*$/.test(typed) || Number(typed) > 100_000) return status('Write whole dollars, 100,000 at most.')
  const done = !typed ? 'Your plan has its usual limit again.'
    : Number(typed) ? `From $${Number(typed)} on top of your plan on, nothing hosted starts any more in a month.`
      : 'Nothing hosted starts any more once your plan is used up.'
  return end('/api/billing/cap', csrf, { cap_usd: typed ? Number(typed) : null }, done)
}

/** The computers and plans that somebody connected. Without an answer the rest of the page stays as it is. */
async function connections(csrf) {
  const { response, body } = await ask('/api/cloud/resources')
  const all = response.ok && body.resources || []
  show('account-connected', all.length > 0)
  const list = $('account-connections')
  list.replaceChildren()
  for (const { id, name } of all) {
    item(list, name, ending('Take back', `Spool Cloud forgets the key that you gave it for ${name}.`,
      () => end('/api/cloud/connect/revoke', csrf, { id }, `${name} is not connected any more.`)))
  }
}

function fill(body) {
  $('account-login').textContent = body.user.login
  notices(body)
  $('account-plan').textContent = body.plan.name ? `${body.plan.name} (${body.plan.status})` : body.plan.status
  const factories = $('account-factories')
  factories.replaceChildren()
  if (!body.factories.length) factories.append(node('li', 'None linked yet.'))
  for (const { id, name } of body.factories) {
    item(factories, name, ending('Unlink', `This removes ${name} and what it saved from Spool Cloud. Its computer keeps all it has.`,
      () => end('/api/cloud/unlink', body.csrf, { factory_id: id }, `${name} is not linked any more.`)))
  }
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
  } else if (!confirming) {
    for (const plan of body.plans) {
      if (!plan.paid) continue
      const label = 'Upgrade to ' + plan.name
      addButton(label, () => checkout(body, plan))
      if (plan.checkout_available?.year === true) {
        addButton(`${label} yearly (${plan.annual})`, () => checkout(body, plan, 'year'))
      }
    }
  }
  $('account-signout').onclick = () => signOut(body.csrf)
  $('account-leave').replaceChildren($('account-signout'), ending('Sign out everywhere',
    'This signs out every browser and every computer of this account.', () => signOut(body.csrf, true)))
}

/** Ask until the plan is there, for two minutes at most. */
async function confirmPayment() {
  status('Your payment is being confirmed. That usually takes less than a minute, and you need not pay again.')
  for (const end = Date.now() + 120_000; Date.now() < end;) {
    const { response, body } = await ask('/api/account')
    if (response.ok && body.plan.subscribed) {
      confirming = false
      // Whoever loads this address later has not just paid.
      history.replaceState(null, '', location.pathname)
      await loadAccount()
      return status(`Your plan is ${body.plan.name} now.`)
    }
    await new Promise(done => setTimeout(done, 3000))
  }
  status('Your payment is not confirmed yet. You need not pay again. Some ways to pay take a few days. Load this page again later, and if your plan is still not here then, write to us at spoolsf.com/contact.')
}

/** What is linked stays, so a plan that has no room for it is not sold. */
function noRoom({ limit, linked, suggestion }, plan, plans) {
  const other = plans.find(({ id }) => id === suggestion)
  return `${plan.name} has room for ${limit} linked factories, and you have ${linked}. Unlink ${linked - limit} under Factories${other ? `, or choose ${other.name}, which has room for all of them` : ''}.`
}

async function checkout({ csrf, plans }, plan, interval) {
  status('Opening checkout…')
  const { response, body } = await send('/api/billing/checkout', csrf, { plan: plan.id, interval })
  if (response.ok && body.url) location.assign(body.url)
  else if (body.error === 'plan_factory_limit') status(noRoom(body, plan, plans))
  else status(REFUSED[body.error] || body.error || REFUSED['Checkout is unavailable'])
}

async function portal(csrf) {
  status('Opening billing…')
  const { response, body } = await send('/api/billing/portal', csrf)
  if (response.ok && body.url) location.assign(body.url)
  else status(REFUSED[body.error] || body.error || REFUSED['Billing is unavailable'])
}

async function signOut(csrf, everywhere = false) {
  const { response } = await send('/api/auth/signout', csrf, { everywhere })
  // Nobody may believe that a lost computer is signed out while it is not.
  if (everywhere && !response.ok) return status('That did not work, so everything is still signed in. Try again in a minute.')
  location.assign('/account')
}

const REFUSED = {
  unknown_code: 'That code is not waiting. It lives for ten minutes. Run spool cloud login again for a new one.',
  // Two sign-ins show a code, and this one is the answer of /account/device.
  'That code is not waiting': 'That code is not waiting here. The one from spool cloud login belongs on the page Allow this computer. Any other lives for ten minutes, so begin that sign-in again for a new one.',
  slow_down: 'Too many tries. Wait a minute, then try again.',
  signed_out: 'You are not signed in any more. Load this page again.',
  'Sign in required': 'You are not signed in any more. Load this page again.',
  'Invalid request': 'That did not work. Load this page again.',
  'Checkout is unavailable': 'Nothing can be bought right now. Try again in a few minutes.',
  'Billing is unavailable': 'Billing is out of reach right now. Try again in a few minutes.',
  checkout_closed: 'Spool Cloud is a private beta, and you cannot buy a plan yet. Ask for access at spoolsf.com/contact.',
  checkout_request_conflict: 'This purchase is being opened already. Wait a moment, then press the button again.',
  unavailable: 'The accounts are out of reach right now. Try again in a minute.',
}

async function approve(csrf) {
  const code = $('device-code').value.trim()
  const cloud = location.pathname === '/cloud/device'
  const { response, body } = await ask(cloud ? '/api/cloud/device/confirm' : '/api/auth/device/approve', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
    body: JSON.stringify(cloud ? { user_code: code } : { user_code: code.toUpperCase(), csrf }),
  })
  status(response.ok ? 'The command line can finish signing in.' : (REFUSED[body.error] || body.error || REFUSED.unavailable))
}

if (location.origin === 'https://spoolsf.com') {
  // Without this script the page still has its link to sign in. With it, that waits for the answer.
  show('account-guest', false)
  status('Looking for your account…')
  if ($('account-page')) loadAccount().then(({ account }) => account && confirming && confirmPayment())
  if ($('device-page')) {
    // The command line shows the code, and a person types it from there.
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
