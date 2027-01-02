// Private, offline test intention model only. No real provider/DB/route/entitlement.
import { randomUUID, randomBytes } from 'node:crypto'
import {createReviewBinding,BindingHeld} from './binding.mjs'
import {time} from './terms.mjs'
const require=(ok,code)=>{if(!ok)throw new BindingHeld(code)}
const exact=(value,keys)=>value!==null&&typeof value==='object'&&
  [Object.prototype,null].includes(Object.getPrototypeOf(value))&&
  Reflect.ownKeys(value).length===keys.length&&keys.every(k=>{
    const d=Object.getOwnPropertyDescriptor(value,k);return d&&Object.hasOwn(d,'value')
  })
const freeze=value=>{
  for(const child of Object.values(value))if(child&&typeof child==='object')freeze(child)
  return Object.freeze(value)
}
const same=(a,b)=>JSON.stringify(a)===JSON.stringify(b)
const subjectFields=['schema','authenticated','owner','acceptedAt']
const selectionFields=['offerVersion','plan','interval','seats','offerDigest']
const resultFields=['schema','clientReference','managed','attestation']
const publicResult=record=>freeze({state:'session_bound_unpaid',testOnly:true,entitlement:false,
  sessionId:record.binding.sessionId})

// One synthetic owner and one initial purchase per model. This is NOT a durable
// store. A production implementation needs a durable transaction/unique owner
// purchase slot and immutable request+reference+session binding before redirect.
// No retry of ambiguous dispatch, including after provider idempotency expiration.
export function createIntentReview({enabled=false,approval,editions,mock}={}){
  if(enabled!==true)return Object.freeze({async issue(){throw new BindingHeld('closed')}})
  const bind=createReviewBinding({approval,editions})
  const a=Object.freeze({...approval})
  require(typeof mock==='function','mock_required')
  let accepted=null,pending=null
  const seen=new Set()
  async function issue(input){
    require(exact(input,['subject','selection']),'input_shape')
    let {subject,selection}=input
    require(exact(subject,subjectFields)&&subject.schema==='spool.synthetic-authenticated-subject.v1'&&
      subject.authenticated===true&&subject.owner===a.owner&&time(subject.acceptedAt),'subject_mismatch')
    require(exact(selection,selectionFields)&&selection.offerVersion===a.offerVersion&&
      selection.plan===a.plan&&selection.interval===a.interval&&selection.seats===a.seats&&
      selection.offerDigest===a.offerDigest,'selection_mismatch')
    // Canonical copies prevent mutation/order differences while work is pending.
    subject=freeze(Object.fromEntries(subjectFields.map(k=>[k,subject[k]])))
    selection=freeze(Object.fromEntries(selectionFields.map(k=>[k,selection[k]])))
    const identity={...subject,...selection}
    if(accepted){
      require(same(identity,accepted.identity),'initial_purchase_already_reserved')
      if(accepted.record)return publicResult(accepted.record)
      if(pending)return pending
      throw new BindingHeld('uncertain_held')
    }
    // Independent generated values; no personal data, client request ID or
    // caller-supplied provider fields. Save the intention before dispatch.
    const requestId='attempt_'+randomUUID()
    const clientReference='intent_'+randomBytes(24).toString('hex')
    const idempotencyKey='checkout_'+randomUUID()
    const letters=Array.from(randomBytes(8),n=>String.fromCharCode(97+n%26)).join('')
    const metadata={user_id:a.owner,plan_id:a.plan,interval:a.interval,
      offer_version:String(a.offerVersion),offer_digest:a.offerDigest}
    const request=freeze({mode:'subscription',customer:a.customerId,
      line_items:[{price:a.priceId,quantity:a.seats,adjustable_quantity:{enabled:false}}],
      managed_payments:{enabled:true},adaptive_pricing:{enabled:false},allow_promotion_codes:false,
      client_reference_id:clientReference,metadata:{...metadata},
      subscription_data:{metadata:{...metadata}},integration_identifier:'spool_test_'+letters,
      success_url:'https://spool-fixture.invalid/checkout/returned',
      cancel_url:'https://spool-fixture.invalid/checkout/canceled'})
    const intent=freeze({schema:'spool.synthetic-checkout-intent.v1',testOnly:true,
      provider:'stripe',mode:'test',accountId:a.accountId,customerId:a.customerId,
      owner:a.owner,requestId,clientReference,idempotencyKey,acceptedAt:subject.acceptedAt,
      offerVersion:a.offerVersion,offerDigest:a.offerDigest,request})
    accepted={identity:freeze(identity),intent,record:null}
    // Set pending before calling the mock, also for reentrant clients.
    pending=Promise.resolve().then(async()=>{
      let output
      try{output=await mock(intent)}catch{throw new BindingHeld('uncertain_held')}
      require(exact(output,resultFields)&&output.schema==='spool.synthetic-intent-response.v1'&&
        output.clientReference===intent.clientReference&&output.managed===true,
        'uncertain_held')
      let binding
      try{binding=bind.accept({subject,selection:{...selection,requestId},attestation:output.attestation})}
      catch{throw new BindingHeld('uncertain_held')}
      require(binding.sessionId.startsWith('cs_test_fixture_')&&!seen.has(binding.sessionId),'uncertain_held')
      seen.add(binding.sessionId)
      // Synthetic binding recorded before caller observes any result.
      accepted.record=freeze({intent,binding})
      return publicResult(accepted.record)
    })
    try{return await pending}finally{pending=null}
  }
  // No redirect or entitlement method. The downstream reducer still requires
  // authentic paid, invoice and subscription evidence, and exact reference.
  return Object.freeze({issue,inspect:()=>accepted?freeze({intent:accepted.intent,record:accepted.record}):null})
}
