/** A single-browser simulation, constructed only by fixture.mjs. No listener,
 * general store, user creation or Spool session issuer is available here. */
import { clearCookie, cookie, randomToken, readRaw, setCookie } from '../site/lib/cloud.mjs'
import { emailPage } from './email-page.mjs'
import { emailProof } from './email-proof.mjs'

export const emailPath = '/api/auth/email'
const origin = 'https://pilot.example.invalid'
const marker = '__Host-spool_email_trial'
const closed = status => new Response('Simulation unavailable', { status })
const formType = 'application/x-www-form-urlencoded'

async function form(request, pending) {
  if (request.headers.get('content-type') !== formType) return null
  const body = await readRaw(request, 256)
  if (body.error) return null
  const fields = new URLSearchParams(body.value)
  const step = fields.get('step'), code = fields.get('code')
  const needsCode = step === 'email' || step === 'totp'
  if (fields.get('attempt') !== pending.nonce || (step !== pending.step && step !== 'cancel')
    || [...fields].length !== (needsCode ? 3 : 2) || (needsCode && !/^[0-9]{6}$/.test(code))) return null
  return { step, code }
}

export function emailTrial({ emailAuth, identify, active, now, until, access }) {
  let pending, busy = false
  const renew = () => {
    pending.nonce = randomToken(16)
    pending.key = randomToken(24)
  }
  const discard = async () => {
    const old = pending
    pending = null
    return !old?.proof || old.proof.close()
  }
  const finish = async response => {
    await discard()
    response.headers.set('Set-Cookie', clearCookie(marker))
    return response
  }
  const issued = response => {
    response.headers.set('Set-Cookie', setCookie(marker, pending.key, until - now()))
    return response
  }
  const next = () => new Response(null, { status: 303, headers: { Location: origin + emailPath } })

  async function handle(request) {
    const post = request.method === 'POST', source = request.headers.get('origin')
    if (request.url !== origin + emailPath || (!post && request.method !== 'GET')
      || ((post || source !== null) && source !== origin)
      || request.headers.has('authorization') || request.headers.has('proxy-authorization')) return closed(403)
    const cookies = (request.headers.get('cookie') || '').split(';')
    if (cookies.filter(part => part.trim().split('=')[0] === marker).length > 1) return closed(403)
    const key = cookie(request, marker)
    if (post && (!pending || pending.key !== key)) return closed(403)
    const who = await identify(request)
    // A lost browser must not lock out the owner. Only a new, verified GitHub
    // session may abandon the earlier form without its cookie. Never resume it.
    if (!post && pending && pending.csrf !== who.csrf && access.fresh(who)) {
      if (!await discard()) return finish(emailPage('retry'))
    }
    if (pending && pending.key !== key) return closed(403)
    const grant = access.forOwner(who.owner)
    const currentGrant = () => active() && grant === access.forOwner(who.owner)
    if (!active() || !grant || (pending && (pending.grant !== grant
      || pending.csrf !== who.csrf || pending.owner !== who.owner))) return finish(closed(403))

    const linked = grant.phase === 'linked'
    const allowed = () => currentGrant() && (who.csrf ? access.fresh(who) : linked)
    if (pending?.proof && !pending.proof.valid()) return finish(emailPage('retry'))
    if (pending && !allowed()) return finish(emailPage('again'))
    if (!post) {
      if (!pending) {
        if (!who.csrf && !linked) return emailPage('guest')
        if (grant.phase === 'paused') return emailPage('paused')
        if (!allowed()) return emailPage(linked ? 'linked' : 'again')
        pending = { ...who, grant, step: linked ? (who.csrf ? 'pause' : 'enter') : grant.phase }
        renew()
      }
      return issued(emailPage(pending.step, pending.nonce))
    }

    const input = await form(request, pending)
    if (!input) return closed(400)
    const { step, code } = input
    if (step === 'done') return finish(emailPage('ended'))
    if (step === 'cancel') return finish(emailPage('canceled'))
    if (step === 'add' || step === 'enter' || step === 'recover') {
      pending.proof = emailProof(emailAuth(), now, allowed, grant)
      const view = await pending.proof.send()
      if (view !== 'code') return finish(emailPage(view))
      pending.step = 'email'
    } else if (step === 'email') {
      await pending.proof.email(code)
      pending.step = 'totp'
    } else if (step === 'totp') {
      await pending.proof.totp(code)
      if (linked && !await pending.proof.close()) return finish(emailPage('retry'))
      pending.step = linked ? 'done' : grant.phase === 'recover' ? 'restore' : 'confirm'
    } else if (step === 'confirm' || step === 'restore') {
      await pending.proof.confirm()
      if (!await pending.proof.close()) return finish(emailPage('retry'))
    }
    // Auth might have taken long enough for a logout or withdrawal.
    const current = await identify(request)
    if (!allowed() || current.csrf !== who.csrf || current.owner !== who.owner) return finish(closed(403))
    if (step === 'pause') {
      if (!access.fresh(current) || !access.withdraw()) return finish(closed(403))
      return finish(next())
    }
    if (!pending.proof.valid()) return finish(emailPage('retry'))
    if (step === 'confirm' || step === 'restore') {
      return finish(access.confirm(grant, current) ? next() : closed(403))
    }
    renew()
    return issued(next())
  }

  return async request => {
    let response
    if (busy) response = closed(409)
    else {
      busy = true
      try { response = await handle(request) }
      catch { response = await finish(active() ? emailPage('retry') : closed(403)) }
      finally { busy = false }
    }
    response.headers.set('Cache-Control', 'private, no-store')
    // A native form needs its same-origin Origin header. No external navigation gets a referrer.
    response.headers.set('Referrer-Policy', 'same-origin')
    response.headers.set('X-Robots-Tag', 'noindex, nofollow')
    return response
  }
}
