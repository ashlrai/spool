// PRIVATE REVIEW ONLY. Not mounted by any router or deployment.
// Dedicated single-fixture service config and transaction store are injected
// by the operator, never by HTTP input. No fallback to the V1 webhook.
import { fail, hostOk, json, secretOk } from '../../site/lib/cloud.mjs'
import { verifyStripe } from '../../site/lib/stripe.mjs'
import { Held, Receipts } from './receipt.mjs'
import {opaqueScope} from './reference.mjs'
import { id, time } from './terms.mjs'

const path = '/api/staging/billing/webhook'
const supported = new Set(['checkout.session.completed','checkout.session.async_payment_succeeded',
  'invoice.paid','customer.subscription.created','customer.subscription.updated','customer.subscription.deleted'])
// Fatal UTF-8 decode and exact re-encoding are required before the existing
// HMAC verifier takes a string. Preserve a BOM rather than stripping it.
// No replacement character may be synthesized from an invalid byte stream.
async function exactRaw(request, max=65536) {
  if (!request.body) return {value:''}
  const reader=request.body.getReader()
  const chunks=[]
  let length=0
  try {
    while (true) {
      const {done,value}=await reader.read()
      if (done) break
      length+=value.byteLength
      if (length>max) { void reader.cancel().catch(()=>{}); return {error:413} }
      chunks.push(value)
    }
  } finally { reader.releaseLock() }
  const raw=Buffer.concat(chunks,length)
  try {
    const value=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(raw)
    return Buffer.from(value,'utf8').equals(raw)?{value}:{error:400}
  } catch { return {error:400} }
}
export function fixtureIngress({ enabled = false, origin, secret, scope, db, archive, storeFor, now = Date.now } = {}) {
  let book
  const fixed = scope && Object.freeze({owner:scope.owner,customer:scope.customer,
    ...(scope.referenceMode===undefined?{}:{referenceMode:scope.referenceMode,testOnly:scope.testOnly,accountId:scope.accountId})})
  // A literal reserved .invalid fixture origin is intentional. A real protected
  // staging origin, separate test-mode Stripe endpoint secret and database
  // principal are a later independently reviewed activation gate.
  if (enabled === true && origin === 'https://spool-receipt-fixture.invalid' &&
      secretOk(secret) && opaqueScope(fixed) && id(fixed?.owner) && id(fixed?.customer) &&
      typeof db?.transaction === 'function' && typeof db?.query === 'function' &&
      typeof archive?.quote === 'function' && typeof storeFor === 'function')
    book = new Receipts(db, archive, storeFor, fixed)
  return async request => {
    if (!book || !hostOk(request,path,origin)) return fail('Not found',404)
    if (request.method !== 'POST') return fail('Method not allowed',405,{Allow:'POST'})
    try {
      const instant = now()
      const raw = await exactRaw(request)
      if (raw.error) return fail('Invalid request',raw.error)
      if (!verifyStripe(raw.value,request.headers.get('stripe-signature'),secret,instant))
        return fail('Invalid signature',400)
      let event
      try { event = JSON.parse(raw.value) } catch { return fail('Invalid request',400) }
      const receivedAt = Math.floor(instant/1000)
      if (!id(event?.id) || !time(event.created) || !time(receivedAt) || event.created > receivedAt ||
          event.livemode !== false || event.object !== 'event' || !supported.has(event.type) ||
          event.data?.object?.customer !== fixed.customer ||
          (opaqueScope(fixed)&&event.account!==undefined&&event.account!==fixed.accountId))
        return fail('Event outside fixture scope',400)
      // Reconcile exact persisted fingerprint before any mutation on every
      // provider delivery. This is a fresh read, not an automatic commit replay.
      const prior = await book.replay(raw.value)
      const result = prior ?? await book.receive(raw.value,receivedAt)
      const decision = typeof result.decision === 'string' && result.decision.startsWith('held:') ? 'held' : result.decision
      if (typeof result.duplicate !== 'boolean' ||
          !['held','recorded','no new receipt','closed','awaiting payment'].includes(decision))
        return fail('Fixture receipt unavailable',503)
      return json({received:true,duplicate:result.duplicate,decision})
    } catch (e) {
      if (e instanceof Held) return fail('Event conflict',409)
      // No retry in this invocation. 503 is not a confirmed rollback or commit;
      // a subsequent independently delivered signed event reconciles again.
      return fail('Fixture receipt unavailable',503)
    }
  }
}
