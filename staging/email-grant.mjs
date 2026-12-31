/** One offline invitation. Only the fixture can supply or replace its verified
 * factor. A provider response or a submitted address cannot create a grant. */
import { address, issuer } from './email-proof.mjs'
import { exactRecord } from './store.mjs'

const fields = ['githubId', 'issuer', 'provider', 'email', 'subject', 'identityId', 'factorId']

function approved(input) {
  if (!exactRecord(input, fields) || input.githubId !== '42' || input.issuer !== issuer
    || input.provider !== 'email' || input.email !== address) return null
  const { subject, identityId, factorId } = input
  if (![subject, identityId, factorId].every(id => typeof id === 'string' && id && id.trim() === id)) return null
  return { subject, identityId, factorId }
}

export function emailGrant(invitation, now) {
  const identity = approved(invitation), retired = new Set()
  let current = identity && { ...identity, phase: 'add' }
  let owner, recent

  // Every transition replaces the object. An old form cannot finish against a
  // replacement, even if the browser and the provider subject are unchanged.
  function withdraw() {
    if (!current || current.phase === 'paused') return false
    retired.add(current.factorId)
    current = current.phase === 'add' ? null : { ...current, phase: 'paused' }
    return true
  }

  return {
    // Bind the proof to the start of this GitHub attempt, then require its
    // successful callback. Returning later cannot renew or transfer the proof.
    begin() {
      const at = now(), grant = current
      return (userId, hash) => {
        if (!userId || !hash || grant !== current) return
        owner ??= userId
        if (owner === userId) recent = { hash, at, grant }
      }
    },
    forOwner(userId) { return userId === owner ? current : null },
    fresh(who) {
      return !!who.csrf && !!recent && who.owner === owner && who.hash === recent.hash
        && recent.grant === current && now() >= recent.at && now() < recent.at + 30
    },
    confirm(grant, who) {
      if (grant !== current || !this.fresh(who) || !['add', 'recover'].includes(grant.phase)) return false
      current = { ...grant, phase: 'linked' }
      return true
    },
    withdraw,
    approveReplacement(input) {
      const next = approved(input)
      if (current?.phase !== 'paused' || !next || next.subject !== identity.subject
        || next.identityId !== identity.identityId || retired.has(next.factorId)) return false
      current = { ...next, phase: 'recover' }
      return true
    },
  }
}
