import assert from 'node:assert/strict'
import { test } from 'node:test'
import { paceModel, paceBins, pacePanel } from './pace.mjs'

const start = Date.parse('2026-01-01T00:00:00Z') / 1000
const now = start + 2*86400 + 300
const stamp = at => new Date(at*1000).toISOString()
const rows = [[start, 3, 1], [start + 900, 2, 2], [now - 3900, 4, 2], [now - 300, 1, 0]]
const report = {started_at:stamp(start), read_at:stamp(now), changes:10, verified:5, pace:{bucket_seconds:900, rows}}

test('the receipt is exact, and old or invalid data is not fabricated', () => {
  assert.deepEqual(paceModel(report), {start,end:now,rows})
  for (const bad of [
    {...report,pace:null}, {...report,verified:6}, {...report,changes:11},
    {...report,pace:{bucket_seconds:1800,rows}}, {...report,pace:{bucket_seconds:900,rows:[rows[1],rows[0],...rows.slice(2)]}},
    {...report,pace:{bucket_seconds:900,rows:[...rows,[now+900,1,1]]}},
    {...report,pace:{bucket_seconds:900,rows:[[start,3,4],...rows.slice(1)]}},
    {...report,pace:{bucket_seconds:900,rows:[[start+1,3,1],...rows.slice(1)]}},
  ]) assert.equal(paceModel(bad),null)
  assert.match(pacePanel({...report,pace:undefined}), /no quarter-hour history/)
  assert.doesNotMatch(pacePanel({...report,pace:undefined}), /data-pace-panel/)
})

test('fine and coarse bins preserve exact period totals, empty intervals and partial edges', () => {
  const model=paceModel(report), totals = bins => [bins.reduce((n,b)=>n+b.all,0),bins.reduce((n,b)=>n+b.verified,0)]
  for (const interval of [900,1800,3600,86400,604800]) {
    const recent=paceBins(model,0,interval), life=paceBins(model,3,interval)
    assert.deepEqual(totals(recent),[5,2])
    assert.deepEqual(totals(life),[10,5])
    assert.equal(recent.at(-1).to,now)
    assert.equal(recent.at(-1).partial,true)
  }
  const half=paceBins(model,0,1800)
  assert.equal(half.length,48)
  assert.equal(half.at(-1).all,1)
  assert.equal(half.at(-2).all,0)
  assert.equal(half.at(-3).all,4)
  assert.equal(half.at(-3).verified,2)
  assert.equal(half.filter(b=>b.all===0).length,46)
  assert.equal(paceBins(model,0,600),null)
  assert.equal(paceBins(model,99,900),null)
})
test('bounded views never silently coarsen and retain totals on older projects', () => {
  const old={...report,started_at:stamp(start-900*86400)}, model=paceModel(old)
  assert.equal(paceBins(model,3,900),null)
  assert.equal(paceBins(model,3,86400),null)
  const bins=paceBins(model,3,604800)
  assert.ok(bins.length<720)
  assert.equal(bins.reduce((n,b)=>n+b.all,0),10)
})
test('the initial static panel has the chart, UTC timestamp, and exact table', () => {
  const html=pacePanel(report)
  assert.match(html,/Landing pace/)
  assert.match(html,/Verified before landing/)
  assert.match(html,/No qualifying check record/)
  assert.match(html,/<strong data-pace-count>5 of 10 verified<\/strong>/)
  assert.match(html,/<time data-pace-at datetime="2026-01-03T00:05:00.000Z">2026-01-03 00:05 UTC<\/time>/)
  assert.match(html,/Showing the dated build receipt\./)
  assert.match(html,/Source commit not recorded/)
  assert.equal((html.match(/data-pace-index="/g)||[]).length,48)
  assert.match(html,/Exact counts by interval/)
  assert.match(html,/class="pace-controls" hidden/)
  assert.match(html,/class="pace-data" hidden/)
})

test('a newer pace receipt keeps the exact interval table open and its summary focused', async () => {
  // Model DOM replacement: innerHTML removes the focused node and creates
  // a closed details element, even when the new table has the same markup.
  const doc = { activeElement: null }, handlers = new Map()
  let table, summary
  const scroll = {scrollWidth:680,clientWidth:320}, hint = {}
  const chart = {
    set innerHTML(html) {
      assert.match(html, /Exact counts by interval/)
      if (doc.activeElement === summary) doc.activeElement = null
      summary = {focus(){doc.activeElement=this}}
      table = {open:false,querySelector:()=>summary}
    },
    querySelector(selector) {
      return {'.pace-table':table,'.pace-table summary':summary,'.pace-scroll':scroll,'.pace-swipe':hint}[selector]
    },
    addEventListener() {},
  }
  const option = {value:'1800',disabled:false}
  const period = {value:'0',addEventListener(){}}
  const interval = {value:'1800',options:[option],selectedOptions:[option],addEventListener(){}}
  const field = () => ({setAttribute(){}})
  const count=field(), date=field(), source=field()
  const panel = {
    ownerDocument:doc, querySelectorAll:()=>[period,interval],
    querySelector(selector) {
      return {'.pace-data':{textContent:JSON.stringify(paceModel(report))},'.pace-chart':chart,
        '.pace-resolution':{},'.pace-controls':{},'[data-pace-count]':count,'[data-pace-at]':date,'[data-pace-source]':source}[selector]
    },
    addEventListener(name,cb){handlers.set(name,cb)},
  }
  const saved = Object.getOwnPropertyDescriptor(globalThis,'document')
  Object.defineProperty(globalThis,'document',{configurable:true,value:{querySelectorAll:()=>[panel]}})
  try { await import('./pace.mjs?reading-state') } finally {
    if (saved) Object.defineProperty(globalThis,'document',saved)
    else delete globalThis.document
  }
  table.open=true
  summary.focus()
  const next = {...report,repository:'ashlrai/spool',branch:'main',commit:'b'.repeat(40),
    read_at:stamp(now+900),changes:12,verified:7,pace:{bucket_seconds:900,rows:[...rows,[now+600,2,2]]}}
  const detail = {receipt:next,accepted:false}
  handlers.get('spool:latest-count')({detail})
  assert.equal(detail.accepted,true)
  assert.equal(count.textContent,'7 of 12 verified')
  assert.equal(table.open,true)
  assert.equal(doc.activeElement,summary)
  table.open=false
  const elsewhere={}
  doc.activeElement=elsewhere
  const later={receipt:{...next,read_at:stamp(now+1800)},accepted:false}
  handlers.get('spool:latest-count')({detail:later})
  assert.equal(later.accepted,true)
  assert.equal(table.open,false)
  assert.equal(doc.activeElement,elsewhere)
})

test('the native public count handler limits methods, upstream, output and cache', async () => {
  const {handler} = await import('./api/latest-numbers.mjs')
  const {project,readCount} = await import('./latest-numbers.mjs')
  const read_at='2026-01-01T00:01:00Z', started_at='2026-01-01T00:00:00Z'
  const publicReceipt={version:1,repository:'ashlrai/spool',branch:'main',commit:'a'.repeat(40),
    read_at,started_at,changes:2,verified:1,history:{step:'hour',rows:[[read_at,2,1,null]]},
    pace:{bucket_seconds:900,rows:[[start,2,1]]},extra:'do not propagate'}
  const now=()=>Date.parse(read_at)
  const base='https://spool.ashlr.ai/api/latest-numbers'
  let calls=0
  const fetcher=async (url,opts)=>{
    calls++
    assert.equal(url,'https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.json')
    assert.deepEqual(opts.headers,{Accept:'application/json'})
    assert.equal(opts.credentials,'omit')
    assert.equal(opts.redirect,'error')
    assert.equal(opts.referrerPolicy,'no-referrer')
    assert.equal(opts.method,'GET')
    return new Response(JSON.stringify(publicReceipt),{headers:{'content-type':'text/plain'}})
  }
  const get=handler(fetcher,now)
  for(const req of [new Request(base,{method:'POST'}),new Request(base+'?query=x'),new Request(base+'/other')]){
    const r=await get(req)
    assert.ok([404,405].includes(r.status))
    assert.equal(r.headers.get('cache-control'),'no-store')
  }
  assert.equal(calls,0)
  const r=await get(new Request(base,{headers:{Cookie:'not-forwarded',Authorization:'not-forwarded'}}))
  assert.equal(r.status,200)
  assert.equal(r.headers.get('Vercel-CDN-Cache-Control'),'public, max-age=60, must-revalidate')
  assert.equal(r.headers.get('cache-control'),'public, max-age=30, must-revalidate')
  assert.deepEqual(await r.json(),project(publicReceipt,{now:now()}))
  assert.equal(calls,1)
  for(const resp of [
    ()=>new Response(JSON.stringify({...publicReceipt,extra:'x'.repeat(2*1024*1024)}),{headers:{'content-type':'application/json'}}),
    ()=>new Response(JSON.stringify(publicReceipt),{headers:{'content-type':'application/json','content-length':'2097153'}}),
    ()=>new Response('invalid',{headers:{'content-type':'application/json'}}),
    ()=>new Response(JSON.stringify({...publicReceipt,repository:'other/repo'}),{headers:{'content-type':'application/json'}}),
    ()=>Response.redirect('https://example.invalid/'),
    ()=>{throw new Error('not available')},
  ]){
    const x=await handler(resp,now)(new Request(base))
    assert.equal(x.status,503)
    assert.equal(x.headers.get('cache-control'),'no-store')
    assert.equal(x.headers.get('Vercel-CDN-Cache-Control'),'no-store')
  }
  assert.equal(project({...publicReceipt,read_at:'2026-01-01T00:00:59Z'},{now:now(),floor:publicReceipt}),null)
  assert.equal(project(publicReceipt,{now:now(),floor:publicReceipt}),null)
  await assert.rejects(readCount(()=>new Promise(()=>{}),base,{signal:AbortSignal.abort()}))
})

/** The public count as adapters/public_numbers.py writes it: something lands in every quarter-hour, and a day of
 * more than a month ago is one row. `repairs` stands for all else that grows there and is not passed on. */
function years(days) {
  const quarter=900,day=86400,first=start,end=first+days*day+6*3600,month=(Math.floor(end/day)-30)*day
  const rows=[]
  for(let at=first;at<=end;at+=quarter){
    if(at<month&&rows.length&&Math.floor(rows.at(-1)[0]/day)===Math.floor(at/day)){rows.at(-1)[1]+=3;rows.at(-1)[2]+=2}
    else rows.push([at,3,2])
  }
  const landed=at=>Math.floor((at-first)/quarter)+1, iso=at=>stamp(at).replace('.000Z','Z')
  const [step,width]=[['hour',3600],['day',day],['week',7*day]].find(([,width])=>days*day<=200*width)??['week',7*day]
  const ends=[]
  for(let at=first;at<end;at+=width)ends.push(at)
  return {version:1,repository:'ashlrai/spool',branch:'main',commit:'a'.repeat(40),started_at:iso(first),read_at:iso(end),
    changes:landed(end)*3,verified:landed(end)*2,history:{step,rows:[...ends,end].map(at=>[iso(at),landed(at)*3,landed(at)*2,null])},
    pace:{bucket_seconds:quarter,rows},
    repairs:Array.from({length:days*2},(_,number)=>({number,created_at:iso(first),closed_at:iso(end)}))}
}

test('the live count goes on for ten years, and past the day when quarter-hours become one row', async () => {
  const {handler} = await import('./api/latest-numbers.mjs')
  const {project,readCount} = await import('./latest-numbers.mjs')
  let floor=null
  // The page was built in the first of these, and each later count follows the one before it.
  for(const days of [20,20.5,50,51,365,3650]){
    const report=years(days),now=Date.parse(report.read_at)
    const answer=await handler(async()=>new Response(JSON.stringify(report,null,1),{headers:{'content-type':'text/plain'}}),()=>now)(new Request('https://spoolsf.com/api/latest-numbers'))
    assert.equal(answer.status,200,`after ${days} days`)
    const seen=project(await readCount(async()=>answer,'/'),{floor,now})
    assert.equal(seen?.changes,report.changes,`after ${days} days`)
    assert.ok(paceModel(seen))
    floor=seen
  }
})

test('a day that has become one row must have what was counted there before', async () => {
  const {project} = await import('./latest-numbers.mjs')
  const now=Infinity,floor=project(years(20.5),{now}),later=years(51)
  assert.ok(project(later,{floor,now}))
  // The 20th day was not over then, so more can have landed on it since.
  for(const [day,change,fits] of [[5,1,false],[5,-1,false],[20,1,true],[20,-80,false]]){
    const other=structuredClone(later)
    other.pace.rows[day][1]+=change;other.pace.rows.at(-1)[1]-=change
    assert.equal(project(other,{now})?.changes,later.changes)
    assert.equal(Boolean(project(other,{floor,now})),fits,`${change} on day ${day}`)
  }
})

test('the build client restores the whole floor before accepting a newer count', async () => {
  const {controller, project} = await import('./latest-numbers.mjs')
  const floor = project(years(1), {now:Infinity}), next = years(2)
  const marker = {...floor, history:{step:floor.history.step}, pace:{bucket_seconds:900}}
  const data = {history:floor.history.rows, pace:floor.pace.rows.map(([,a,v],i)=>[i ? 1 : start/900,a,v])}
  const doc = {visibilityState:'visible', querySelector:()=>({textContent:JSON.stringify(marker)})}
  let tick = Date.parse(next.read_at), response = structuredClone(next)
  const state = rows => controller({doc, rows, location:new URL('https://spoolsf.com/'), clock:()=>tick, paint:()=>true,
    fetcher:async()=>Response.json(response)})
  for (const rows of [null, {...data, history:[]}, {...data, pace:data.pace.slice(1)},
    {...data, pace:[[String(start/900),3,2], ...data.pace.slice(1)]}]) assert.equal(state(rows).eligible(), false)
  const client = state(data)
  assert.deepEqual(client.receipt(), floor)
  // Same totals, but a landing moved between closed quarters.
  response.pace.rows[1][1]++
  response.pace.rows[2][1]--
  assert.ok(project(response, {now:tick}))
  assert.equal(await client.poll(), false)
  assert.deepEqual(client.receipt(), floor)
  response = next
  assert.equal(await client.poll(), false)
  tick += 60000
  assert.equal(await client.poll(), true)
  assert.deepEqual(client.receipt(), project(next, {now:tick}))
})

test('diagnostic pages never start public count refresh, with or without a receipt', async () => {
  const {boot,controller} = await import('./latest-numbers.mjs')
  const read_at='2026-01-01T00:01:00Z', started_at='2026-01-01T00:00:00Z'
  const receipt={version:1,repository:'ashlrai/spool',branch:'main',commit:'a'.repeat(40),
    read_at,started_at,changes:2,verified:1,history:{step:'hour',rows:[[read_at,2,1,null]]},
    pace:{bucket_seconds:900,rows:[[start,2,1]]}}
  for(const [path,eligible] of [['/',true],['/numbers',true],['/?look',false],['/?look=',false],
    ['/?look=1',false],['/?%6cook=1',false],['/?look=0&look=1',false],['/look',false],
    ['/look?look=1',false],['/docs',false]]) {
    for(const present of [true,false]){
      let calls=0, events=0
      const doc={visibilityState:'visible',querySelector:q=>q==='[data-latest-receipt]'&&present?{textContent:JSON.stringify(receipt)}:null,
        addEventListener:()=>events++}
      const win={location:new URL('https://spool.ashlr.ai'+path),addEventListener:()=>events++,setInterval:()=>events++}
      const fetcher=async()=>{calls++;throw new Error('synthetic refusal')}
      const expected=eligible&&present
      assert.equal(Boolean(boot(win,doc,fetcher)),expected,path)
      await new Promise(queueMicrotask)
      await new Promise(queueMicrotask)
      assert.equal(calls,expected?1:0,path)
      assert.equal(events,expected?4:0,path)
      const state=controller({doc,location:win.location,fetcher})
      assert.equal(state.eligible(),expected,path)
      if(!expected)assert.equal(await state.poll(),false,path)
    }
  }
})

test('star evidence is optional, dated and independent of the verified count', async () => {
  const {project,controller}=await import('./latest-numbers.mjs')
  const started_at='2026-01-01T00:00:00Z', base=Date.parse(started_at)
  const receipt=(minute,changes=2,verified=1,extra={})=>{
    const read_at=new Date(base+minute*60000).toISOString().replace('.000Z','Z')
    return {version:1,repository:'ashlrai/spool',branch:'main',commit:'a'.repeat(40),started_at,read_at,changes,verified,
      history:{step:'hour',rows:[[read_at,changes,verified,null]]},pace:{bucket_seconds:900,rows:[[base/1000,changes,verified]]},...extra}
  }
  const at=minute=>receipt(minute).read_at
  const history=(count,observed_at)=>({kind:'observed_github_counts',count,observed_at,rows:[[observed_at,count]]})
  const raw=receipt(1,2,1,{stars:8,star_history:history(8,at(1))})
  const first=project(raw,{now:Date.parse(at(1))})
  assert.deepEqual(first.star,{count:8,observed_at:at(1)})
  const capturedAfterStart='2026-01-01T00:01:05Z'
  const timed=project(receipt(1,2,1,{stars:8,star_history:history(8,capturedAfterStart)}),{now:Date.parse(capturedAfterStart)})
  assert.deepEqual(timed.star,{count:8,observed_at:capturedAfterStart})
  assert.equal('star_history' in first,false)
  assert.deepEqual(project(first,{now:Date.parse(at(1))}),first)
  // Server and client accept the count evidence without propagating an entire chart or arbitrary fields.
  for(const extra of [{},{stars:-1},{stars:'9'},{stars:Infinity},{stars:9,star_history:history(8,at(2))},
    {stars:9,star_history:history(9,at(4))},{stars:9,star_history:history(9,'2025-12-31T23:59:00Z')},
    {stars:9,star_history:history(9,'2026-02-30T00:00:00Z')},{star:{count:-1,observed_at:at(2)}}]){
    const n=project(receipt(2,3,2,extra),{floor:first,now:Date.parse(at(2))})
    assert.equal(n.changes,3);assert.equal('star' in n,false)
  }
  const node=(textContent='')=>({textContent,attrs:{},setAttribute(k,v){this.attrs[k]=v},getAttribute(k){return this.attrs[k]}})
  const path=node(),label=node(),curve={...node(),querySelector:q=>q==='path'?path:label}
  const total=node(),workAt=node(),stars={...node('8 stars'),hidden:false}
  let starTime=node();starTime.setAttribute('datetime',at(1))
  const note={text:'Counted ',querySelector:()=>starTime,replaceChildren(text,time){this.text=text;starTime=time}}
  const embedded=node(JSON.stringify(first))
  const map={'[data-latest-receipt]':embedded,'[data-latest-curve]':curve,'[data-latest-total]':total,'[data-latest-at]':workAt,'[data-latest-star-total]':stars,'#star-date':note}
  const doc={visibilityState:'visible',querySelector:q=>map[q]??null,createElement:()=>node()}
  const incoming=[
    receipt(2,2,1,{stars:7,star_history:history(7,at(2))}), // unstar
    receipt(3,3,2,{stars:9,star_history:history(9,at(5))}), // invalid future observation
    receipt(4,3,2), // absent
    receipt(5,3,2,{stars:9,star_history:history(9,at(1))}), // older observation
    receipt(6,3,2,{stars:0}), // valid legacy zero
  ]
  let tick=1,calls=0
  const location=new URL('https://spoolsf.com/'),clock=()=>Date.parse(at(tick))
  const state=controller({doc,location,clock,fetcher:async(url)=>{
    assert.equal(url,'https://spoolsf.com/api/latest-numbers');calls++
    return new Response(JSON.stringify(project(incoming.shift(),{now:clock()})),{headers:{'content-type':'application/json'}})
  }})
  for(const [minute,expected,observed,work] of [[2,'7 stars',2,2],[3,'7 stars',2,3],[4,'7 stars',2,3],[5,'7 stars',2,3],[6,'0 stars',6,3]]){
    tick=minute
    assert.equal(await state.poll(),true)
    assert.equal(stars.textContent,expected)
    assert.equal(starTime.getAttribute('datetime'),at(observed))
    assert.match(total.textContent,new RegExp('of '+work+' changes'))
    assert.equal(await state.poll(),false)
  }
  assert.equal(calls,5)
})

test('download projection carries only reconciled bounded counters, not asset metadata',async()=>{
  const {project}=await import('./latest-numbers.mjs')
  const started_at='2026-01-01T00:00:00Z',read_at='2026-01-01T00:01:00Z'
  const raw={version:1,repository:'ashlrai/spool',branch:'main',commit:'a'.repeat(40),started_at,read_at,changes:2,verified:1,
    history:{step:'hour',rows:[[read_at,2,1,null]]},pace:{bucket_seconds:900,rows:[[Date.parse(started_at)/1000,2,1]]}}
  const d={kind:'github_release_assets',observed_at:read_at,total:10,platforms:{macOS:{app:4,cli:1},Linux:{app:0,cli:2},Windows:{app:1,cli:2}}}
  const now=Date.parse(read_at)
  assert.deepEqual(project({...raw,downloads:{...d,assets:[{private:'never sent'}]}},{now}).downloads,d)
  for(const downloads of [null,{...d,total:11},{...d,total:'10'},{...d,observed_at:'2026-01-01T00:00:00Z'},
    {...d,observed_at:'2026-01-01T00:03:00Z'},{...d,platforms:{...d.platforms,Windows:{app:-1,cli:4}}},{...d,platforms:{...d.platforms,Other:{app:0,cli:0}}},
    {...d,platforms:{...d.platforms,Linux:{app:Number.MAX_SAFE_INTEGER,cli:2}}}])assert.equal(project({...raw,downloads},{now}).downloads,undefined)
})

test('a retained landing receipt reports its age without changing totals or polling', async () => {
  const {controller,project}=await import('./latest-numbers.mjs')
  const started_at='2026-01-01T00:00:00Z', base=Date.parse(started_at)
  const receipt=minute=>{
    const read_at=new Date(base+minute*60000).toISOString().replace('.000Z','Z')
    return {version:1,repository:'ashlrai/spool',branch:'main',commit:'a'.repeat(40),
      started_at,read_at,changes:2,verified:1,history:{step:'hour',rows:[[read_at,2,1,null]]},
      pace:{bucket_seconds:900,rows:[[base/1000,2,1]]}}
  }
  let tick=45,calls=0,paints=0,answer=receipt(1)
  const latest={textContent:''}, embedded={textContent:JSON.stringify(receipt(1))}
  const doc={visibilityState:'visible',querySelector:q=>q==='[data-latest-receipt]'?embedded:q==='[data-latest-status]'?latest:null}
  const make=()=>controller({doc,location:new URL('https://spoolsf.com/numbers'),clock:()=>base+tick*60000,
    pace:()=>{paints++;return true},fetcher:async()=>{calls++;if(!answer)throw Error('offline');return Response.json(answer)}})
  const state=make(),aged=/at least 45 minutes old/
  assert.equal(await state.poll(),false) // retained 44 minutes
  assert.doesNotMatch(latest.textContent,aged)
  assert.equal(await state.poll(),false)
  tick=46
  assert.equal(await state.poll(),false) // retained exactly 45 minutes
  assert.match(latest.textContent,aged)
  answer=null;tick=47
  assert.equal(await state.poll(),false)
  assert.match(latest.textContent,aged)
  assert.deepEqual(state.receipt(),project(receipt(1),{now:Infinity}))
  assert.equal(paints,0)
  tick=50;answer=receipt(4)
  assert.equal(await state.poll(),true) // accepted but already old
  assert.match(latest.textContent,aged)
  assert.deepEqual(state.receipt(),project(receipt(4),{now:Infinity}))
  tick=51;answer=receipt(51)
  assert.equal(await state.poll(),true)
  assert.doesNotMatch(latest.textContent,aged)
  assert.deepEqual(state.receipt(),project(receipt(51),{now:Infinity}))
  assert.equal(calls,5);assert.equal(paints,2)
  doc.visibilityState='hidden';tick=100
  const previous=latest.textContent
  assert.equal(await state.poll(),false)
  assert.equal(latest.textContent,previous);assert.equal(calls,5)
  doc.visibilityState='visible';embedded.textContent='null'
  assert.equal(await make().poll(),false);assert.equal(calls,5)
  embedded.textContent=JSON.stringify(receipt(200));answer=null
  assert.equal(await make().poll(),false)
  assert.doesNotMatch(latest.textContent,aged)
  assert.equal(calls,6)
})
