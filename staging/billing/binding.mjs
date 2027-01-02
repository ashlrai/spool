// PRIVATE INACTIVE REVIEW CONTRACT ONLY. This module has no route, connection,
// environment reading, payment request, authorization, or entitlement side effect.
// Its attestation and subject are trusted synthetic fixture inputs; a real
// provider sandbox and authenticated subject are NOT established by this code.
import {createHash} from 'node:crypto'
import {Archive,id,time} from './terms.mjs'

const hash=value=>createHash('sha256').update(JSON.stringify(value)).digest('hex')
const digest=value=>typeof value==='string'&&/^[a-f0-9]{64}$/.test(value)
const fixtureAccount=value=>id(value)&&value.startsWith('acct_fixture_')
const fixturePrice=value=>id(value)&&value.startsWith('price_fixture_')
const exact=(value,fields)=>{
  if(!value||typeof value!=='object'||Array.isArray(value))return false
  if(![Object.prototype,null].includes(Object.getPrototypeOf(value)))return false
  return Reflect.ownKeys(value).length===fields.length&&fields.every(field=>{
    const descriptor=Object.getOwnPropertyDescriptor(value,field)
    return descriptor&&Object.hasOwn(descriptor,'value')
  })
}
const approvalFields=['schema','provider','mode','livemode','accountId','owner','customerId','offerVersion',
  'plan','interval','seats','priceId','unitCents','currency','settlementMode','offerDigest']
const subjectFields=['schema','authenticated','owner','acceptedAt']
const selectionFields=['requestId','offerVersion','plan','interval','seats','offerDigest']
const attestationFields=['schema','provider','mode','livemode','accountId','owner','customerId','sessionId','requestId',
  'checkoutMode','priceId','quantity','unitCents','currency','interval','offerDigest','adjustableQuantity','lineCount','createdAt']

export class BindingHeld extends Error{
  constructor(code){super('Test offer binding held');this.code=code}
}
const require=(ok,code)=>{if(!ok)throw new BindingHeld(code)}

/** A caller may only supply reviewed synthetic approvals. No default account,
 * catalog, price, provider mode, or owner is inferred from the request. */
export function createReviewBinding({approval,editions}={}){
  require(exact(approval,approvalFields),'approval_shape')
  const a=Object.freeze({...approval})
  require(a.schema==='spool.test-offer-approval.v1'&&a.provider==='stripe'&&a.mode==='test'&&a.livemode===false&&
    fixtureAccount(a.accountId)&&fixturePrice(a.priceId)&&id(a.owner)&&id(a.customerId),'test_scope_required')
  // The local V4 proof covers only managed initial Team, exactly two seats,
  // monthly, USD, fixed quantity. Do not broaden this to other sale shapes.
  require([1,2].includes(a.offerVersion)&&a.plan==='team'&&a.interval==='month'&&a.seats===2&&
    a.unitCents===3900&&a.currency==='usd'&&a.settlementMode==='managed'&&digest(a.offerDigest),'unsupported_fixture_offer')
  require(Array.isArray(editions)&&editions.length>0&&editions.length<=2,'archive_required')
  let terms
  try{
    const archive=new Archive(editions)
    terms=archive.quote(a.owner,a.customerId,{version:a.offerVersion,plan:a.plan,interval:a.interval,seats:a.seats,mode:a.settlementMode})
  }catch{throw new BindingHeld('unverified_archive')}
  require(terms.price===a.priceId&&terms.unit===a.unitCents&&terms.currency===a.currency&&terms.digest===a.offerDigest,
    'approval_offer_mismatch')
  // Store the canonical archive content hash, not an environment price or
  // current mutable plan selection. V2 remains an inactive fixture edition.
  const catalogDigest=createHash('sha256').update(terms.source).digest('hex')

  function accept({subject,selection,attestation}={}){
    require(exact(subject,subjectFields)&&subject.schema==='spool.synthetic-authenticated-subject.v1'&&
      subject.authenticated===true&&subject.owner===a.owner&&time(subject.acceptedAt),'subject_mismatch')
    require(exact(selection,selectionFields)&&id(selection.requestId)&&selection.offerVersion===a.offerVersion&&
      selection.plan===a.plan&&selection.interval===a.interval&&selection.seats===a.seats&&
      selection.offerDigest===a.offerDigest,'selection_mismatch')
    // This object is a synthetic checkout attestation, not a Stripe response
    // parser or an authentication assertion. Real mappings need a reviewed
    // trusted, test-only acquisition path before a separate integration.
    require(exact(attestation,attestationFields)&&attestation.schema==='spool.synthetic-checkout-attestation.v1'&&
      attestation.provider===a.provider&&attestation.mode==='test'&&attestation.livemode===false&&
      attestation.accountId===a.accountId&&attestation.owner===a.owner&&attestation.customerId===a.customerId&&
      id(attestation.sessionId)&&attestation.requestId===selection.requestId&&attestation.checkoutMode==='subscription',
      'checkout_scope_mismatch')
    require(attestation.priceId===a.priceId&&attestation.quantity===a.seats&&attestation.unitCents===a.unitCents&&
      attestation.currency===a.currency&&attestation.interval===a.interval&&attestation.offerDigest===a.offerDigest&&
      attestation.adjustableQuantity===false&&attestation.lineCount===1&&time(attestation.createdAt)&&
      attestation.createdAt>=subject.acceptedAt,'checkout_terms_mismatch')
    const binding={schema:'spool.test-accepted-binding.v1',provider:a.provider,mode:'test',testOnly:true,
      accountId:a.accountId,owner:a.owner,customerId:a.customerId,sessionId:attestation.sessionId,
      requestId:selection.requestId,acceptedAt:subject.acceptedAt,checkoutCreatedAt:attestation.createdAt,
      offerVersion:a.offerVersion,plan:a.plan,interval:a.interval,seats:a.seats,priceId:a.priceId,
      unitCents:a.unitCents,currency:a.currency,settlementMode:a.settlementMode,
      offerDigest:a.offerDigest,catalogDigest}
    return Object.freeze({...binding,bindingDigest:hash(binding)})
  }
  // Verify a persisted immutable record against the independently supplied
  // reviewed approval + trusted subject/attestation. A plain hash alone is
  // not authorization, proof of payment, or protection against an attacker
  // who can rewrite the database; an actual immutable ledger is still needed.
  function verify(record,context){
    const expected=accept(context)
    require(exact(record,Object.keys(expected))&&Object.keys(expected).every(key=>record[key]===expected[key]),
      'binding_mismatch')
    return expected
  }
  return Object.freeze({accept,verify})
}
