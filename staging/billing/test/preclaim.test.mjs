// Offline fake wire + exact real transaction controller/fixture HMAC ingress.
// No sockets, database credentials, provider calls or actual SQL execution.
import assert from 'node:assert/strict'
import {test} from 'node:test'
import {createHmac} from 'node:crypto'
import {fixtureIngress as candidate} from '../ingress.mjs'
import {privateTransactions} from '../transaction-controller.mjs'
import {bindFixtureTransport} from '../transport.mjs'
import {archive,now,receivedAt,trio,accepted,terms} from './fixture.mjs'
globalThis.fetch=()=>assert.fail('No network')
const scope={owner:'pair',customer:'cus_pair',referenceMode:'opaque-test-v1',testOnly:true,accountId:'acct_fixture_v4_scoped'}
const secret='synthetic-local-fixture-not-a-provider-secret'
const origin='https://spool-receipt-fixture.invalid'
const request=event=>{
 const raw=JSON.stringify(event),h=createHmac('sha256',secret).update(receivedAt+'.'+raw).digest('hex')
 return new Request(origin+'/api/staging/billing/webhook',{method:'POST',body:raw,headers:{'stripe-signature':'t='+receivedAt+',v1='+h}})
}
function rig({row=null,binding=null,sqlError=false,commitUnknown=false}={}){
 const commands=[]
 const line={hold(){},end(){},async result(sql,args){
  commands.push(sql)
  if(sql==='BEGIN ISOLATION LEVEL READ COMMITTED')return {command:'BEGIN',state:'T'}
  if(sql==='ROLLBACK')return {command:'ROLLBACK',state:'I'}
  if(sql==='COMMIT'){if(commitUnknown)throw Error('no commit acknowledgement');return {command:'COMMIT',state:'I'}}
  if(sql.startsWith('SELECT * FROM review_offer')){
   if(sqlError){const e=Object.assign(Error('synthetic SQL failure'),{code:'42501',transactionState:'E'});throw e}
   return {state:'T',command:'SELECT',rows:row?[row]:[],fields:row?Object.keys(row).map(name=>({name,dataTypeID:25})):[]}
  }
  if(sql.includes('FROM review_intent_binding'))return {state:'T',command:'SELECT',rows:binding?[binding]:[],
    fields:binding?Object.keys(binding).map(name=>({name,dataTypeID:25})):[]}
  assert.fail('unexpected preclaim query '+sql)
 }}
 return {...bindFixtureTransport(async sql=>{assert(sql.startsWith('SELECT * FROM review_seen'));return []},
   privateTransactions(async()=>line)),commands}
}
const run=async(ingress,event,options)=>{
 const r=rig(options)
 const reply=await ingress({enabled:true,origin,secret,scope,archive,db:r.db,storeFor:r.storeFor,now})(request(event))
 assert(!r.commands.some(s=>/^INSERT|^UPDATE|^DELETE/.test(s)))
 return {status:reply.status,commands:r.commands}
}
test('V5c returns 409 after read-only confirmed commit for unbound event',async()=>{
 const green=await run(candidate,trio.invoice)
 assert.equal(green.status,409);assert.equal(green.commands.at(-1),'COMMIT')
})
test('wrong ref and missing binding no-write conflicts are 409, not authorization',async()=>{
 const row={owner:accepted.owner,customer:accepted.customer,request:accepted.request,session:accepted.session,
  digest:terms.digest,mode:'managed'}
 const binding={account:scope.accountId,owner:row.owner,customer:row.customer,request:row.request,session:row.session,
  digest:row.digest,reference:'intent_'+'a'.repeat(48)}
 for(const patch of [{row,binding},{row,binding:null},{row,binding:{...binding,account:'acct_fixture_wrong'}}]){
  const green=await run(candidate,trio.checkout,patch)
  assert.equal(green.status,409);assert.equal(green.commands.at(-1),'COMMIT')
 }
})
test('SQL error and unknown COMMIT remain 503; no misclassified domain refusal',async()=>{
 const error=await run(candidate,trio.invoice,{sqlError:true})
 assert.equal(error.status,503);assert.equal(error.commands.at(-1),'ROLLBACK')
 const unknown=await run(candidate,trio.invoice,{commitUnknown:true})
 assert.equal(unknown.status,503);assert.equal(unknown.commands.at(-1),'COMMIT')
})
