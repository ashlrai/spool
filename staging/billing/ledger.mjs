// Private source-only ledger for trusted reviewed synthetic intention inputs.
// No provider dispatch, network, database credentials, or entitlement.
import { createHash } from 'node:crypto'
import {check,id,time} from './terms.mjs'
import {opaqueRef,opaqueScope} from './reference.mjs'
const sha=value=>createHash('sha256').update(JSON.stringify(value)).digest('hex')
const one=async(db,sql,args)=>(await db.query(sql,args)).rows[0]
const exact=(record,expected)=>record&&Object.entries(expected).every(([k,v])=>record[k]===v)
const stringAccepted=value=>String(value)
export class IntentLedger {
 #db;#scope;#archive;#binding
 constructor({db,scope,archive,binding}){
  check(opaqueScope(scope),'invalid opaque scope')
  this.#db=db;this.#scope=Object.freeze({...scope});this.#archive=archive;this.#binding=binding
 }
 #fact(intent,selection){
  const s=this.#scope
  check(intent?.schema==='spool.synthetic-checkout-intent.v1'&&intent.testOnly===true&&
    intent.provider==='stripe'&&intent.mode==='test'&&intent.accountId===s.accountId&&
    intent.owner===s.owner&&intent.customerId===s.customer&&
    id(intent.requestId)&&opaqueRef(intent.clientReference)&&
    typeof intent.idempotencyKey==='string'&&/^checkout_[a-f0-9-]{36}$/.test(intent.idempotencyKey)&&time(intent.acceptedAt),
    'invalid intent')
  const terms=this.#archive.quote(s.owner,s.customer,{version:selection.offerVersion,plan:selection.plan,interval:selection.interval,seats:selection.seats,mode:'managed'})
  check(terms.seats===2&&terms.unit===3900&&terms.digest===selection.offerDigest&&
    intent.offerVersion===terms.version&&intent.offerDigest===terms.digest,'intent offer mismatch')
  const r=intent.request
  check(r?.mode==='subscription'&&r.customer===s.customer&&
    r.line_items?.length===1&&r.line_items[0].price===terms.price&&r.line_items[0].quantity===2&&
    r.line_items[0].adjustable_quantity?.enabled===false&&r.managed_payments?.enabled===true&&
    r.adaptive_pricing?.enabled===false&&r.allow_promotion_codes===false&&r.client_reference_id===intent.clientReference,
    'invalid request shape')
  // Never dispatch the request from this ledger. Binding to its complete
  // saved digest is necessary, but not sufficient to authorize the real API.
  return {account:s.accountId,owner:s.owner,customer:s.customer,request:intent.requestId,
    reference:intent.clientReference,idem:intent.idempotencyKey,accepted:stringAccepted(intent.acceptedAt),
    digest:terms.digest,terms:JSON.stringify(terms),body_sha:sha(r)}
 }
 async reserve(intent,selection){
  const f=this.#fact(intent,selection)
  try{
   return await this.#db.transaction(async tx=>{
    const won=await one(tx,`INSERT INTO review_intent(account,owner,customer,request,reference,idem,accepted,digest,terms,body_sha)
      VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING RETURNING request`,Object.values(f))
    // Only an acknowledged commit with a newly inserted slot is a reservation.
    // It is NOT provider permission, and no dispatch method exists.
    return won?{state:'reserved',dispatch:false}:{state:'held',dispatch:false}
   })
  }catch{return {state:'held',dispatch:false}}
 }
 async bind(intent,selection,record,context){
  const f=this.#fact(intent,selection)
  check(context?.clientReference===f.reference&&context.managed===true,'response reference mismatch')
  const b=this.#binding.verify(record,context)
  check(b.accountId===f.account&&b.owner===f.owner&&b.customerId===f.customer&&b.requestId===f.request&&
    b.offerDigest===f.digest&&String(b.acceptedAt)===f.accepted&&
    b.sessionId.startsWith('cs_test_fixture_')&&context.attestation.requestId===f.request,
    'intent binding mismatch')
  try{
   await this.#db.transaction(async tx=>{
    const found=await one(tx,`SELECT account,owner,customer,request,reference,idem,accepted::text,digest,terms,body_sha
      FROM review_intent WHERE account=$1 AND owner=$2 AND customer=$3 FOR UPDATE`,[f.account,f.owner,f.customer])
    check(exact(found,f),'missing intent reservation')
    const terms=JSON.parse(f.terms)
    const fields=[f.owner,f.customer,f.request,b.sessionId,f.accepted,f.terms,f.digest,'managed',terms.unit*terms.seats]
    await tx.query(`INSERT INTO review_offer(owner,customer,request,session,accepted,terms,digest,mode,subtotal)
      VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING`,fields)
    const offer=await one(tx,`SELECT owner,customer,request,session,accepted::text,terms,digest,mode,subtotal::text
      FROM review_offer WHERE owner=$1 FOR UPDATE`,[f.owner])
    check(exact(offer,{owner:f.owner,customer:f.customer,request:f.request,session:b.sessionId,
      accepted:f.accepted,terms:f.terms,digest:f.digest,mode:'managed',subtotal:String(terms.unit*terms.seats)}),'offer conflict')
    await tx.query(`INSERT INTO review_intent_binding(account,owner,customer,session,request,reference,digest,binding_sha)
      VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING`,[f.account,f.owner,f.customer,b.sessionId,f.request,f.reference,f.digest,b.bindingDigest])
    const saved=await one(tx,`SELECT account,owner,customer,session,request,reference,digest,binding_sha
      FROM review_intent_binding WHERE account=$1 AND owner=$2 AND customer=$3`,[f.account,f.owner,f.customer])
    check(exact(saved,{account:f.account,owner:f.owner,customer:f.customer,session:b.sessionId,request:f.request,
      reference:f.reference,digest:f.digest,binding_sha:b.bindingDigest}),'binding conflict')
   })
   // Must read acknowledged immutable binding independently, not trust the
   // transaction callback return, before reporting even unpaid session bound.
   return await this.readBound(intent,selection,record,context)
  }catch{return {state:'held',entitlement:false}}
 }
 async readBound(intent,selection,record,context){
  const f=this.#fact(intent,selection)
  check(context?.clientReference===f.reference&&context.managed===true,'response reference mismatch')
  const b=this.#binding.verify(record,context)
  check(b.accountId===f.account&&b.owner===f.owner&&b.customerId===f.customer&&b.requestId===f.request&&
    b.offerDigest===f.digest&&String(b.acceptedAt)===f.accepted,'intent binding mismatch')
  try{
   const row=await one(this.#db,`SELECT b.account,b.owner,b.customer,b.session,b.request,b.reference,b.digest,b.binding_sha,
      i.idem,i.body_sha,i.accepted::text,i.terms FROM review_intent_binding b
      JOIN review_intent i USING(account,owner,customer,request,reference,digest)
      WHERE b.account=$1 AND b.owner=$2 AND b.customer=$3`,[f.account,f.owner,f.customer])
   if(exact(row,{...f,session:b.sessionId,binding_sha:b.bindingDigest}))
    return {state:'bound_unpaid',entitlement:false,session:b.sessionId}
  }catch{}
  return {state:'held',entitlement:false}
 }
}
