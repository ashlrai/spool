/** Test-only form for the offline browser. No JavaScript, remote assets or real destinations. */
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { address } from './email-proof.mjs'

const account = readFileSync(new URL('./account.html', import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const css = account.split('<style>')[1].split('</style>')[0] + `
main { min-width: 0; overflow-wrap: anywhere }
header { flex-wrap: wrap; justify-content: space-between; gap: 4px }
header span { color: var(--dye); letter-spacing: 0; font: 600 .8rem/1.5 system-ui, sans-serif }
@media (max-width: 380px) {
  header { font-size: 1rem }
  h1 { margin-top: 22px; font-size: 1.8rem }
}
label { display: block; margin-top: 22px; font-weight: 600 }
input {
  display: block; min-width: 0; width: 100%; padding: 12px; margin-top: 8px; border: 1px solid var(--soft);
  background: var(--paper); color: var(--ink); font: 1.45rem monospace; letter-spacing: .2em;
  border-radius: 10px; text-align: center;
}
.cancel { background: transparent; color: var(--dye); margin-top: 4px }
footer { margin-top: 18px }
`
const hash = createHash('sha256').update(css).digest('base64')
const views = {
  guest: ['Start with GitHub', 'Sign in to the invited test account first.'],
  add: ['Link a test email', 'Verify ' + address + ' and the enrolled authenticator. You’ll confirm the link afterward.', 'Request test code'],
  enter: ['Sign in with email', 'Use ' + address + ' and the enrolled authenticator for this simulation.', 'Request test code'],
  email: ['Check your test inbox', 'Enter the six digits for ' + address + '.', 'Verify email', 'Email code'],
  totp: ['Check your authenticator', 'Use the current six digits from the simulated authenticator.', 'Verify authenticator', 'Authenticator code'],
  confirm: ['Confirm the link', 'Use ' + address + ' to sign in to the invited test account?', 'Link test email'],
  linked: ['Test email linked', 'Sign out to try email. To pause email sign-in, sign in again with GitHub and return here.'],
  again: ['Sign in again with GitHub', 'Return to your account, sign out and sign back in before changing your test email.'],
  pause: ['Pause email sign-in?', 'This stops email sign-in immediately. Your GitHub access stays the same. To restore email, you’ll need an approved replacement authenticator.', 'Pause email sign-in'],
  paused: ['Email sign-in paused', 'Ask the test provider to verify your replacement authenticator. Then sign in again with GitHub and return here.'],
  recover: ['Restore email sign-in', 'Verify the same test email and your approved replacement authenticator.', 'Request test code'],
  restore: ['Confirm recovery', 'Restore sign-in for ' + address + ' with the replacement authenticator?', 'Restore test email'],
  canceled: ['Check canceled', 'No account settings have changed.'],
  ended: ['Simulation ended', 'The test session has been cleared.'],
  done: ['Test sign-in complete', 'This simulation gives no access to a Spool account or connected services.', 'End simulation'],
  retry: ['Check the details', 'We couldn’t finish the check. Start again with fresh test codes.'],
  wait: ['Try again later', 'Too many requests. Wait a few minutes before trying again.'],
}

export function emailPage(step, nonce) {
  const [title, copy, submit, label] = views[step]
  const form = (action, text, field) => `<form method="post" autocomplete="off">
    <input type="hidden" name="attempt" value="${nonce}">
    <input type="hidden" name="step" value="${action}">
    ${field ? `<label for="code">${field}</label>
    <input id="code" name="code" type="text" inputmode="numeric" autocomplete="one-time-code"
      aria-describedby="instructions" title="Enter six digits."
      pattern="[0-9]{6}" maxlength="6" required autofocus>` : ''}
    <button type="submit" class="${action === 'cancel' ? 'cancel' : ''}">${text}</button>
  </form>`
  const again = step === 'retry' || step === 'wait'
  return new Response(`<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${title} · Spool Cloud simulation</title><style>${css}</style></head>
<body><main><header>Spool Cloud <span>Offline simulation</span></header>
<h1>${title}</h1><p id="instructions">${copy}</p>
${submit ? form(step, submit, label) : again ? '<a href="/api/auth/email">Start again</a>' : '<a href="/account">Back to account</a>'}
${submit && step !== 'done' ? form('cancel', 'Cancel') : ''}
<footer>Test codes only. No email is sent.</footer></main></body></html>`, {
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Content-Security-Policy': `default-src 'none'; style-src 'sha256-${hash}'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`,
    },
  })
}
