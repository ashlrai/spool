import test from 'node:test'
import assert from 'node:assert/strict'
import {starSeries,starChart} from './numbers.mjs'

const at='2026-12-27T17:50:00Z'
const rows=[['2026-12-22T10:00:00Z',10],['2026-12-25T12:00:00Z',7],[at,8]]
const fixture={stars:8,read_at:at,star_history:{kind:'observed_github_counts',count:8,observed_at:at,rows}}
test('observed history permits unstars, gaps and a count under ten',()=>{
  assert.deepEqual(starSeries(fixture),fixture.star_history)
  const html=starChart(fixture)
  assert.match(html,/8 GitHub stars observed December 27, 2026 at 17:50 UTC/)
  assert.match(html,/M0\.00 0\.00L[0-9.]+ 30\.00L100\.00 20\.00/)
  assert.match(html,/Missing days are not measured/)
  assert.match(html,/Observed star counts/)
  assert.match(html,/December 25, 2026 at 12:00 UTC/)
})
test('legacy, conflicting, future-invalid shape and duplicate date do not draw estimated totals',()=>{
  assert.equal(starChart({stars:12,history:{rows:[[at,1,1,12]]}}),'')
  for(const change of [
    {count:7},{observed_at:'bad'},{observed_at:'2026-12-28T00:00:00Z',rows:[['2026-12-28T00:00:00Z',8]]},{rows:[[at,7]]},{rows:[[at,8],[at,8]]},
    {rows:[['2026-02-30T00:00:00Z',1],[at,8]]},{rows:[[at,true]]},{rows:[[at,'8']]},
  ]){
    assert.equal(starChart({...fixture,star_history:{...fixture.star_history,...change}}),'')
  }
})
test('only one observation is not a fabricated curve; real zero is shown',()=>{
  const html=starChart({stars:0,read_at:at,star_history:{kind:'observed_github_counts',count:0,observed_at:at,rows:[[at,0]]}})
  assert.match(html,/0 GitHub stars observed/)
  assert.doesNotMatch(html,/<svg/)
  assert.match(html,/<td>0<\/td>/)
})

test('live star endpoint reads only the public repository and returns a bounded dated scalar',async()=>{
  const {handler}=await import('./api/latest-stars.mjs')
  const now=()=>Date.parse('2026-12-28T07:35:00Z'),url='https://spoolsf.com/api/latest-stars'
  let calls=0
  const get=handler(async(upstream,opts)=>{
    calls++
    assert.equal(upstream,'https://api.github.com/repos/ashlrai/spool')
    assert.equal(opts.credentials,'omit');assert.equal(opts.redirect,'error')
    assert.deepEqual(opts.headers,{Accept:'application/json'})
    return new Response(JSON.stringify({full_name:'ashlrai/spool',stargazers_count:12,private_field:'not forwarded'}),{headers:{'content-type':'application/json'}})
  },now)
  for(const request of [new Request(url,{method:'POST'}),new Request(url+'?x=1')])assert.ok([404,405].includes((await get(request)).status))
  assert.equal(calls,0)
  const response=await get(new Request(url,{headers:{Authorization:'not forwarded',Cookie:'not forwarded'}}))
  assert.equal(response.status,200)
  assert.equal(response.headers.get('Vercel-CDN-Cache-Control'),'public, max-age=60, must-revalidate')
  assert.deepEqual(await response.json(),{repository:'ashlrai/spool',count:12,observed_at:'2026-12-28T07:35:00.000Z'})
  for(const bad of [{full_name:'other/spool',stargazers_count:12},{full_name:'ashlrai/spool',stargazers_count:-1},{full_name:'ashlrai/spool',stargazers_count:'12'}]){
    const r=await handler(()=>new Response(JSON.stringify(bad),{headers:{'content-type':'application/json'}}),now)(new Request(url))
    assert.equal(r.status,503);assert.equal(r.headers.get('Cache-Control'),'no-store')
  }
  const refused=await handler(()=>new Response('',{status:429}),now)(new Request(url))
  assert.equal(refused.status,503)
})

test('hero stars advance independently of work receipts, allow unstars, and retain the last count',async()=>{
  const {starController}=await import('./latest-numbers.mjs')
  const base=Date.parse('2026-12-28T07:35:00Z'),at=m=>new Date(base+m*60000).toISOString()
  const node=(textContent='')=>({textContent,attrs:{},setAttribute(k,v){this.attrs[k]=v},getAttribute(k){return this.attrs[k]}})
  const total={...node('11 stars'),hidden:false};let time=node();time.setAttribute('datetime',at(0))
  const note={querySelector:()=>time,replaceChildren(_,next){time=next}}
  const doc={visibilityState:'visible',querySelector:q=>q==='#star-date'?note:q==='[data-latest-star-total]'?total:null,createElement:()=>node()}
  let tick=1,calls=0
  const payload=(count,minute)=>({repository:'ashlrai/spool',count,observed_at:at(minute)})
  const readings=[payload(12,1),payload(11,2),null,payload(99,1),payload(10,5)]
  const state=starController({doc,location:new URL('https://spoolsf.com/'),clock:()=>base+tick*60000,fetcher:async url=>{
    calls++;assert.equal(url,'https://spoolsf.com/api/latest-stars')
    return new Response(JSON.stringify(readings.shift()),{headers:{'content-type':'application/json'}})
  }})
  for(const [m,count,updated] of [[1,'12 stars',true],[2,'11 stars',true],[3,'11 stars',false],[4,'11 stars',false],[5,'10 stars',true]]){
    tick=m;assert.equal(await state.poll(),updated);assert.equal(total.textContent,count);assert.equal(await state.poll(),false)
  }
  doc.visibilityState='hidden';tick=6;assert.equal(await state.poll(),false)
  assert.equal(calls,5)
  for(const path of ['https://spoolsf.com/?look','https://spoolsf.com/numbers','https://spool.ashlr.ai/'])
    assert.equal(starController({doc,location:new URL(path),fetcher:()=>{throw new Error('must not poll')}}).eligible(),false)
})
