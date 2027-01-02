// Private inactive direct-Request app seam. Synthetic fixtures only, no router,
// network, live credential, provider request, session issuance or entitlement.
import {currentSession,requireCsrf} from '../../site/lib/account.mjs'
import {fail,json,hostOk,readJson,secretOk} from '../../site/lib/cloud.mjs'
import {createIntentReview} from './intent.mjs'
import {createReviewBinding,BindingHeld} from './binding.mjs'
import {IntentLedger} from './ledger.mjs'
import {opaqueScope} from './reference.mjs'
const origin='https://spool-checkout-fixture.invalid',path='/api/staging/billing/checkout'
const selectionFields=['offerVersion','plan','interval','seats','offerDigest']
const exact=(x,fields)=>x&&typeof x==='object'&&!Array.isArray(x)&&
 Object.getPrototypeOf(x)===Object.prototype&&Object.keys(x).length===fields.length&&fields.every(k=>Object.hasOwn(x,k))
export function fixtureCheckout({enabled=false,approvedOrigin,approval,editions,archive,scope,sessionSecret,sessionStore,db,simulateProvider,now=Date.now}={}){
 let binding,ledger,fixedApproval,fixedScope
 if(enabled===true&&approvedOrigin===origin&&secretOk(sessionSecret)&&opaqueScope(scope)&&
  approval?.owner===scope.owner&&approval?.customerId===scope.customer&&approval?.accountId===scope.accountId&&
  typeof simulateProvider==='function'&&typeof sessionStore?.sessionByHash==='function'&&typeof sessionStore?.userById==='function'){
  try{
   fixedApproval=Object.freeze({...approval})
   fixedScope=Object.freeze({...scope})
   binding=createReviewBinding({approval:fixedApproval,editions})
   ledger=new IntentLedger({db,scope:fixedScope,archive,binding})
  }catch{}
 }
 return async request=>{
  if(!ledger||!hostOk(request,path,origin))return fail('Not found',404)
  if(request.method!=='POST')return fail('Method not allowed',405,{Allow:'POST'})
  if(request.headers.get('origin')!==origin||request.headers.has('authorization'))return fail('Forbidden',403)
  try{
   const instant=now()
   const current=await currentSession(request,sessionStore,instant,sessionSecret)
   if(!current)return fail('Signed out',401)
   // This is a fixed one-owner fixture. The approved scope is independent of
   // the browser session and body; never fall back to customer metadata.
   if(current.user.user_id!==fixedScope.owner||current.session.user_id!==fixedScope.owner)
     return fail('Forbidden',403)
   const parsed=await readJson(request)
   if(parsed.error)return fail('Invalid request',parsed.error)
   const csrf=requireCsrf(request,current.session,parsed.value)
   if(csrf)return csrf
   if(!exact(parsed.value,selectionFields))return fail('Invalid selection',400)
   const selection={...parsed.value}
   const subject={schema:'spool.synthetic-authenticated-subject.v1',authenticated:true,
      owner:fixedScope.owner,acceptedAt:Math.floor(instant/1000)}
   let context
   const intent=createIntentReview({enabled:true,approval:fixedApproval,editions,mock:async generated=>{
    // Inactive simulation only: never invoke a real provider. Only an exact
    // acknowledged durable reservation allows this synthetic callback.
    const reserved=await ledger.reserve(generated,selection)
    if(reserved.state!=='reserved')throw new BindingHeld('reservation_held')
    const output=await simulateProvider(generated)
    context={subject,selection:{...selection,requestId:generated.requestId},attestation:output?.attestation,
      clientReference:output?.clientReference,managed:output?.managed}
    return output
   }})
   await intent.issue({subject,selection})
   const record=intent.inspect()?.record
   if(!record||!context)return fail('Test Checkout held',409)
   const accepted=await ledger.bind(record.intent,selection,record.binding,context)
   if(accepted.state!=='bound_unpaid')return fail('Test Checkout held',409)
   // The prior ledger already performed independent exact readback. The
   // response is synthetic evidence only. No real URL/session grant or redirect.
   return json({testOnly:true,state:'bound_unpaid',entitlement:false})
  }catch(e){
   if(e instanceof BindingHeld)return fail('Test Checkout held',409)
   return fail('Test Checkout unavailable',503)
  }
 }
}
