/** One offline attempt. The injected client owns both checks. A caller supplies no
 * provider, identity, factor, session or tokens through the form. */
import { requestCode } from './delivery.mjs'

export const address = 'reader@example.invalid'
const issuer = 'https://identity.example.invalid/auth/v1'
const present = value => typeof value === 'string' && value.length > 0
function requireProof(ok) {
  if (!ok) throw new Error('Incomplete test sign-in')
}

export function emailProof(auth, now, active) {
  const started = now()
  let until = started + 60, first, challengeId, challenged, verifiedToken
  const check = () => requireProof(active() && now() < until)
  async function result(operation) {
    check()
    const reply = await operation()
    check()
    requireProof(reply?.error === null && reply.data)
    return reply.data
  }

  // Ask the provider about the exact returned token. An identity list alone never
  // says which method was used. This trial accepts just one isolated email identity.
  async function proof(token, second = false) {
    requireProof(present(token))
    const { claims } = await result(() => auth.getClaims(token))
    const { user } = await result(() => auth.getUser(token))
    const fresh = (method, since) => claims.amr.some(entry => entry.method === method
      && Number.isSafeInteger(entry.timestamp) && entry.timestamp >= since && entry.timestamp <= now())
    requireProof(claims.iss === issuer && claims.aud === 'authenticated' && claims.role === 'authenticated'
      && claims.is_anonymous === false && present(claims.sub) && present(claims.session_id)
      && Number.isSafeInteger(claims.exp) && claims.exp > now()
      && Number.isSafeInteger(claims.iat) && claims.iat >= started && claims.iat <= now()
      && claims.aal === (second ? 'aal2' : 'aal1') && Array.isArray(claims.amr)
      && claims.amr.length === (second ? 2 : 1) && fresh('otp', started) && (!second || fresh('totp', challenged)))
    const identity = user.identities?.[0], factors = user.factors?.filter(f => f.status === 'verified')
    requireProof(user.id === claims.sub && user.is_anonymous === false && user.email === address
      && Number.isFinite(Date.parse(user.email_confirmed_at)) && user.identities.length === 1
      && identity.provider === 'email' && identity.user_id === user.id && present(identity.identity_id)
      && factors.length === 1 && factors[0].factor_type === 'totp' && present(factors[0].id))
    const factorId = factors[0].id
    const binding = JSON.stringify([issuer, 'email', user.id, identity.identity_id, address, factorId])
    if (second) requireProof(binding === first.binding && claims.session_id === first.session)
    until = Math.min(until, claims.exp)
    return { binding, session: claims.session_id, factorId }
  }

  return {
    valid: () => active() && now() < until,
    async send() {
      check()
      const view = await requestCode({ method: 'email', destination: address, captchaToken: 'simulation' },
        input => auth.signInWithOtp(input))
      check()
      return view.step
    },
    async email(code) {
      const { session } = await result(() => auth.verifyOtp({ type: 'email', email: address, token: code }))
      first = await proof(session.access_token)
      challenged = now()
      const challenge = await result(() => auth.mfa.challenge({ factorId: first.factorId }))
      requireProof(challenge.type === 'totp' && present(challenge.id) && Number.isSafeInteger(challenge.expires_at))
      until = Math.min(until, challenge.expires_at)
      check()
      challengeId = challenge.id
    },
    async totp(code) {
      requireProof(challengeId)
      const { access_token } = await result(() => auth.mfa.verify({ factorId: first.factorId, challengeId, code }))
      const { binding } = await proof(access_token, true)
      verifiedToken = access_token
      return binding
    },
    async confirm() {
      return (await proof(verifiedToken, true)).binding
    },
    async close() {
      // Always discard this client's state. Never sign another browser out.
      const client = auth
      auth = verifiedToken = null
      if (!client) return true
      try { return (await client.signOut({ scope: 'local' }))?.error === null }
      catch { return false }
    },
  }
}
