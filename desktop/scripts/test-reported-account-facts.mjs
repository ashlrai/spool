import test from 'node:test'
import assert from 'node:assert/strict'
import {blank,blankBalance,validBalance,describeBalance,valid,identity,uniqueIdentity,key,read,write,summary} from '../src/reportedAccountFacts.ts'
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

test('separate reported percentages and money retain exact date-only evidence and expire without admission',async()=>{
  const now=Date.parse('2030-01-01T10:00:00.000Z')/1000
  const weekly={...blankBalance,meter:'Weekly',value:'1.234567',observedAt:'2030-01-01T10:00:00.000Z',boundary:'reset',date:'2030-01-07'}
  const daily={...weekly,meter:'Daily credit',unit:'USD_left',value:'0',boundary:'reset',date:'2030-01-02',zone:'UTC'}
  const promo={...daily,meter:'Promo credit',value:'',boundary:'expiry',date:'2030-02-01'}
  const facts={...sample,balances:[weekly,daily,promo]}
  assert.equal(valid(facts),true)
  assert.equal(describeBalance(weekly,now).label,'Reported: Weekly 98.765433% left')
  assert.equal(describeBalance(weekly,now,true).label,'Reported: Weekly 1.234567% used')
  assert.equal(describeBalance(weekly,now).date,'Reset 2030-01-07, time unknown')
  assert.equal(describeBalance(weekly,now+300).label,'Old report: Weekly 98.765433% left')
  assert.equal(describeBalance(weekly,now-1).label,'Time unconfirmed: Weekly unknown')
  assert.equal(describeBalance(weekly,now-1).date,'Reset date unknown')
  assert.equal(describeBalance(daily,now).label,'Reported: Daily credit USD 0 left')
  assert.equal(describeBalance(promo,now).label,'Reported: Promo credit unknown')
  assert.equal(describeBalance(promo,now).date,'Expiry 2030-02-01 UTC, time unknown')
  const store=makeStore(),a=await key(scope),b=await key(identity('workspace-a','sample-pool',{...account,id:'team'}))
  write(store,a,facts)
  assert.equal(read(store,b),null)
  write(store,b,{...sample,balances:[promo]})
  assert.deepEqual(read(store,a).balances,[weekly,daily,promo])
  assert.deepEqual(read(store,b).balances,[promo])
  assert.equal(describeBalance(read(store,a).balances[0],now+300).short,'Old report: 98.765433% left')
  write(store,a,{...read(store,a),asOf:'2030-02-02T00:00:00.000Z',fee:'20'})
  assert.equal(read(store,a).balances[0].observedAt,weekly.observedAt)
  assert.equal(valid({...facts,balances:[weekly,{...weekly,meter:'weekly'}]}),false)
  for(const invalid of [{value:'100.000001'},{value:'-1'},{date:'2030-02-30'},{date:'2030-01-07T12:00:00Z'},{observedAt:'2030-01-01'},{reset_at:1893456000},{zone:'PST'},{meter:'a\nother'}])
    assert.equal(validBalance({...weekly,...invalid}),false)
})

test('provider receipts reject mismatched scope and never conflate independent meters',async()=>{
  const {previewReport}=await import('../src/reportedAccountFacts.ts')
  const account={id:'team',name:'Team',kind:'Subscription',mark:'grok'}
  const now=1893492000,observedAt=new Date(now*1000).toISOString(),old=new Date((now-301)*1000).toISOString()
  const boundary={kind:'reset',date:'2030-01-07',zone:'unknown'}
  const receipt={version:1,source:'grok-team',account:{id:'team',name:'Team',providerAccount:'Example login',workspace:'Example team'},readings:[
    {id:'primary',surface:'team-billing',value:'92',observedAt,boundary},{id:'other',surface:'team-billing',value:'0',observedAt:old,boundary},
    {id:'bot',surface:'bot-usage',value:'1.234567',observedAt,boundary},{id:'credit',surface:'team-billing',value:'250',observedAt,boundary:{...boundary,kind:'expiry'}},
    {id:'overage',surface:'team-billing',value:'disabled',observedAt,boundary:{kind:'unknown',date:'',zone:'unknown'}}]}
  const preview=(r=receipt,a=account,user='Example login',workspace='Example team')=>previewReport(JSON.stringify(r),a,user,workspace,now)
  const result=preview()
  assert.equal(result.rows.length,5)
  assert.match(result.rows[0],/Grok Models monthly 8% left/)
  assert.match(result.rows[1],/Old report: Other Models monthly 100% left/)
  assert.match(result.rows[2],/Bot weekly 98.765433% left. Reset 2030-01-07 \(date only\)/)
  assert.match(result.rows[3],/USD 250 left. Expiry/)
  assert.match(result.rows[4],/Additional usage: disabled/)
  assert.equal(preview(receipt,{...account,id:'personal'}),null)
  assert.equal(preview(receipt,account,'Other login'),null)
  assert.equal(preview(receipt,account,'Example login','Other workspace'),null)
  assert.equal(preview({...receipt,source:'grok-personal'}),null)
  assert.equal(preview({...receipt,readings:[{...receipt.readings[0],surface:'bot-usage'}]}),null)
  assert.equal(preview({...receipt,readings:[receipt.readings[0],receipt.readings[0]]}),null)
  assert.equal(preview({...receipt,readings:[{...receipt.readings[0],boundary:{...boundary,date:'2030-02-30'}}]}),null)
  assert.match(preview({...receipt,readings:[{...receipt.readings[0],observedAt:new Date((now+1)*1000).toISOString()}]}).rows[0],/Time unconfirmed: Grok Models monthly unknown. Reset date unknown/)
  assert.equal(preview({...receipt,readings:[receipt.readings[0]]}).missing.length,4)
  const duetAccount={id:'duet',name:'Duet',kind:'Subscription',mark:'claude-duet'}
  const duet={...receipt,source:'duet',account:{...receipt.account,id:'duet',name:'Duet'},readings:[
    {id:'daily',surface:'duet-usage',value:'0',observedAt,boundary},
    {id:'weekly',surface:'duet-usage',value:'',observedAt:old,boundary},
    {id:'renewal',surface:'duet-usage',value:'500',observedAt,boundary},
    {id:'expiry',surface:'duet-usage',value:'',observedAt,boundary:{...boundary,kind:'expiry'}},
    {id:'claude',surface:'duet-usage',value:'15',observedAt,boundary}]}
  const d=preview(duet,duetAccount)
  assert.match(d.rows[0],/Duet daily promotion USD 0 left/)
  assert.match(d.rows[1],/Old report: Duet weekly promotion unknown/)
  assert.match(d.rows[2],/USD 500 \(renewal amount, not current balance\)/)
  assert.match(d.rows[3],/Duet promotion unknown. Expiry 2030-01-07/)
  assert.match(d.rows[4],/Shared Claude weekly 85% left/)
  assert.equal(preview(duet,account),null)
  assert.equal(preview({...duet,readings:[{...duet.readings[3],value:'500'}]},duetAccount),null)
})
