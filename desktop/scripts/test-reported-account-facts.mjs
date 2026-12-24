import test from 'node:test'
import assert from 'node:assert/strict'
import {blank,valid,identity,uniqueIdentity,key,read,write,summary} from '../src/reportedAccountFacts.ts'
const account={id:'sample',kind:'Subscription',groups:['a','b'],maker:'Example'}
const scope=identity('workspace-a','sample-pool',account)
const sample={...blank,fee:'0',cap:'25.20',period:'monthly',enforcement:'soft',state:'disabled',asOf:'2026-01-01T00:00:00.000Z'}
const makeStore=()=>{
 const m=new Map()
 return {getItem:k=>m.get(k)??null,setItem:(k,v)=>m.set(k,v),removeItem:k=>m.delete(k)}
}
test('persist, recall and exact clear do not mutate other data',async()=>{
 const s=makeStore(),k=await key(scope),other=await key(identity('workspace-b','sample-pool',account))
 s.setItem('unrelated','unchanged')
 assert.equal(write(s,k,sample),true);assert.deepEqual(read(s,k),sample)
 assert.equal(write(s,other,sample),true);assert.equal(write(s,k,null),true)
 assert.equal(read(s,k),null);assert.deepEqual(read(s,other),sample);assert.equal(s.getItem('unrelated'),'unchanged')
})
test('identity and pool changes never inherit a record',async()=>{
 const k=await key(scope),s=makeStore();write(s,k,sample)
 for(const id of [identity('other','sample-pool',account),identity('workspace-a','other',account),identity('workspace-a','sample-pool',{...account,id:'other'}),identity('workspace-a','sample-pool',{...account,groups:['new']}),identity('workspace-a','sample-pool',{...account,maker:'other'})])assert.equal(read(s,await key(id)),null)
 assert.equal(await key(identity('workspace-a','sample-pool',{...account,groups:['b','a']})),k)
 assert.equal(identity('workspace-a','sample-pool',{...account,uses:'parent'}),'')
})
test('strict validation distinguishes unknown, zero and disabled',()=>{
 assert.equal(valid(sample),true);assert.ok(summary(sample)[0].endsWith('USD 0'))
 assert.equal(summary(sample)[2],'Reported provider state: disabled')
 assert.equal(summary({...sample,fee:'',state:'unknown'})[0],'Reported monthly plan fee: unknown')
 for(const partial of [{fee:'1e9'},{cap:'-1'},{fee:'01'},{currency:'OTHER'},{asOf:'2026-02-30T00:00:00.000Z'},{extra:true}])assert.equal(valid({...sample,...partial}),false)
})
test('storage failures fail closed and unrelated keys are refused',()=>{
 const s=makeStore(),bad={getItem(){throw Error()},setItem(){throw Error()},removeItem(){throw Error()}}
 s.setItem('unrelated','yes');assert.equal(write(s,'unrelated',null),false);assert.equal(s.getItem('unrelated'),'yes')
 assert.equal(read(bad,'spool.reported-facts.v3:'+'0'.repeat(64)),null)
 assert.equal(write(bad,'spool.reported-facts.v3:'+'0'.repeat(64),sample),false)
})

test('same id but distinct account kind has an independent existing-format identity; exact duplicates are refused',async()=>{
  const org={...account,kind:'Organization',groups:[]},rows=[account,org]
  const plan=uniqueIdentity('workspace-a','sample-pool',account,rows)
  const organization=uniqueIdentity('workspace-a','sample-pool',org,rows)
  assert.equal(plan,scope)
  assert.equal(organization,identity('workspace-a','sample-pool',org))
  const s=makeStore(),p=await key(plan),o=await key(organization)
  assert.notEqual(p,o)
  assert.equal(write(s,p,sample),true)
  assert.equal(write(s,o,{...sample,fee:'34'}),true)
  assert.deepEqual(read(s,p),sample);assert.equal(read(s,o).fee,'34')
  assert.equal(uniqueIdentity('workspace-a','sample-pool',account,[...rows,{...account,groups:['b','a']}]),'')
  assert.equal(uniqueIdentity('workspace-a','sample-pool',org,[...rows,account]),organization)
  assert.equal(uniqueIdentity('workspace-a','sample-pool',account,[...rows].reverse()),plan)
  assert.notEqual(uniqueIdentity('workspace-b','sample-pool',account,rows),plan)
  assert.notEqual(uniqueIdentity('workspace-a','other-pool',account,rows),plan)
})
