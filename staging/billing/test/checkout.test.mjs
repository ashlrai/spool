import {test} from 'node:test'
import assert from 'node:assert/strict'
import {fixtureCheckout} from '../checkout.mjs'
import {rig} from './rig.mjs'
import {hmac,sha256} from '../../../site/lib/cloud.mjs'
import {archive,now,accepted,terms,trio} from './fixture.mjs'
import {editions} from './fixture.mjs'
globalThis.fetch=()=>assert.fail('no network')
const origin='https://spool-checkout-fixture.invalid',path='/api/staging/billing/checkout'
const sessionSecret='synthetic-fixture-only-session-secret-no-real-data'
const token='synthetic-cookie-fixture-only'
const csrf=hmac(sessionSecret,'csrf:'+token)
const scope={referenceMode:'opaque-test-v1',testOnly:true,accountId:'acct_fixture_v4_scoped',owner:'pair',customer:'cus_pair'}
const approval={schema:'spool.test-offer-approval.v1',provider:'stripe',mode:'test',livemode:false,
 accountId:scope.accountId,owner:scope.owner,customerId:scope.customer,offerVersion:1,plan:'team',
 interval:'month',seats:2,priceId:terms.price,unitCents:3900,currency:'usd',
 settlementMode:'managed',offerDigest:terms.digest}
const selection={offerVersion:1,plan:'team',interval:'month',seats:2,offerDigest:terms.digest}
function request({body=selection,where=origin+path,source=origin,key=token,proof=csrf,method='POST',extra={}}={}){
 return new Request(where,{method,headers:{origin:source,'content-type':'application/json',...key?{cookie:'spool_session='+key}:{},
  ...proof?{'x-csrf-token':proof}:{},...extra},...(method==='POST'?{body:JSON.stringify(body)}:{})})
}
function fixture({owner='pair',respond=i=>({schema:'spool.synthetic-intent-response.v1',clientReference:i.clientReference,managed:true,
 attestation:{schema:'spool.synthetic-checkout-attestation.v1',provider:'stripe',mode:'test',livemode:false,accountId:i.accountId,owner:i.owner,
 customerId:i.customerId,sessionId:'cs_test_fixture_mock_session',requestId:i.requestId,checkoutMode:'subscription',priceId:i.request.line_items[0].price,
 quantity:i.request.line_items[0].quantity,unitCents:3900,currency:'usd',interval:'month',offerDigest:i.offerDigest,
 adjustableQuantity:false,lineCount:1,createdAt:Math.floor(now()/1000)}})}={}){
 const r=rig();let calls=0
 const opts={enabled:true,approvedOrigin:origin,approval,editions,archive,scope,sessionSecret,db:r.db,now,
  sessionStore:{sessionByHash:async hash=>hash===sha256(token)?{user_id:owner}:null,userById:async uid=>({user_id:uid})},
  simulateProvider:i=>{calls++;assert.equal(r.state().intent.request,i.requestId);assert.equal(r.state().offer,undefined);return respond(i)}}
 return {opts,r,calls:()=>calls,app:fixtureCheckout(opts)}
}
test('default closed, wrong approved scope, direct route only, browser session/CSRF required',async()=>{
 const f=fixture()
 assert.equal((await fixtureCheckout({...f.opts,enabled:false})(request())).status,404)
 assert.equal((await fixtureCheckout({...f.opts,scope:{...scope,testOnly:false}})(request())).status,404)
 assert.equal((await f.app(request({where:'https://spoolsf.com'+path}))).status,404)
 assert.equal((await f.app(request({method:'GET'}))).status,405)
 assert.equal((await f.app(request({source:'https://example.invalid'}))).status,403)
 assert.equal((await f.app(request({key:''}))).status,401)
 assert.equal((await f.app(request({proof:''}))).status,403)
 assert.equal((await f.app(request({extra:{authorization:'Bearer synthetic-not-allowed-token'}}))).status,403)
 assert.equal((await fixture({owner:'other'}).app(request())).status,403)
 assert.equal(f.calls(),0);assert.deepEqual(f.r.state(),{})
})
test('body cannot select account/owner/customer/price/redirect/terms substitutes',async()=>{
 const f=fixture()
 for(const patch of [{owner:'other'},{accountId:'acct_fixture_other'},{customer:'other'},{priceId:'price_fixture_wrong'},
  {success_url:'https://example.invalid'}])assert.equal((await f.app(request({body:{...selection,...patch}}))).status,400)
 for(const patch of [{seats:3},{offerVersion:2},{offerDigest:'a'.repeat(64)}])
  assert.equal((await f.app(request({body:{...selection,...patch}}))).status,409)
 assert.equal(f.calls(),0);assert.deepEqual(f.r.state(),{})
})
test('authenticated accepted exact offer reserves before mock, persists exact session before success, only one dispatch across fresh handlers',async()=>{
 const f=fixture(),otherHandler=fixtureCheckout(f.opts)
 const results=await Promise.all([f.app(request()),otherHandler(request())])
 assert.deepEqual(results.map(x=>x.status).sort(),[200,409])
 const body=await results.find(x=>x.status===200).json()
 assert.deepEqual(body,{testOnly:true,state:'bound_unpaid',entitlement:false})
 assert(f.r.state().binding);assert.equal(f.r.state().offer.owner,'pair')
 assert.equal(f.r.state().intent.reference,f.r.state().binding.reference)
 assert.equal((await fixtureCheckout(f.opts)(request())).status,409);assert.equal(f.calls(),1)
})
test('unknown reservation commit holds without any mock; unknown/ambiguous response never binds',async()=>{
 const f=fixture();f.r.fault('ack')
 assert.equal((await f.app(request())).status,409)
 assert.equal((await fixtureCheckout(f.opts)(request())).status,409)
 assert.equal(f.calls(),0);assert.equal(f.r.state().binding,undefined)
 for(const response of [undefined,[],{schema:'invalid'}]){
  const f=fixture({respond:()=>response})
  assert.equal((await f.app(request())).status,409)
  assert.equal((await fixtureCheckout(f.opts)(request())).status,409)
  assert.equal(f.calls(),1);assert.equal(f.r.state().offer,undefined)
 }
})
test('binding rollback holds, no session or entitlement result',async()=>{
 const f=fixture();f.r.fault('binding')
 assert.equal((await f.app(request())).status,409)
 assert.equal(f.r.state().offer,undefined);assert.equal(f.r.state().binding,undefined)
 assert.equal((await f.app(request())).status,409);assert.equal(f.calls(),1)
})
