import {test} from 'node:test'
import assert from 'node:assert/strict'
import {fixture} from '../../fixture.mjs'
import {fixtureIngress} from '../ingress.mjs'
import {Receipts} from '../receipt.mjs'
import {archive,now} from './fixture.mjs'
test('existing private staging never exposes new billing paths, even with its trusted fixture ingress',async()=>{
 const f=fixture()
 for(const path of ['/api/staging/billing/checkout','/api/staging/billing/webhook','/staging/billing/checkout.mjs']){
  const reply=await f.ask(path,{method:'POST'})
  assert.equal(reply.status,404);assert.match(reply.headers.get('cache-control'),/no-store/)
 }
 assert.deepEqual(f.events,[]);assert.deepEqual(f.calls,[])
})
test('settlement reducer has no legacy scope, metering or direct acceptance surface',async()=>{
 assert.throws(()=>new Receipts({},archive,()=>({}),undefined),/opaque scope/)
 assert.throws(()=>new Receipts({},archive,()=>({}),{owner:'pair',customer:'cus_pair'}),/opaque scope/)
 const scope={owner:'pair',customer:'cus_pair',accountId:'acct_fixture_v4_scoped',referenceMode:'opaque-test-v1',testOnly:true}
 const book=new Receipts({},archive,()=>({}),scope)
 for(const k of ['record','totals','accept','view'])assert.equal(typeof book[k],'undefined')
 const handler=fixtureIngress({enabled:true,origin:'https://spoolsf.com',secret:'synthetic-fixture-not-provider-secret',scope,archive,now})
 assert.equal((await handler(new Request('https://spoolsf.com/api/staging/billing/webhook',{method:'POST'}))).status,404)
})
