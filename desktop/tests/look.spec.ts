import { type Page } from '@playwright/test'
import { expect, home, test, visit } from './app'
import { appearanceResting, glance, mateWork, mood, resting } from '../src/accounts'
import { demo, stuck } from './demo'
import { reportedCloudWorking } from '../src/reportedCloud'
import { headline, jobName, jobNumber, jobSays, jobsOf, jobTitle, nextStatus, revisionId, toReview, waits } from '../src/model'
import type { Account, Job, Operation, Outside, Reading, ReportedCloud, Snapshot, Worker } from '../src/types'

// A made-up fleet. No engine, account or provider is contacted.
// A worker can load this file minutes before a test starts. For exact ages
// and countdowns, give the browser the same time as the fixture.
const now=Math.floor(Date.now()/1000)
const agent=(group:string,more:Partial<Worker>={}):Worker=>({group,billing:'subscription',peer:null,remote:false,windows:[],probe:true,state:'ready',blocked:null,model:null,
  capabilities:[],slot_limit:4,units:1,context_bytes:4096,observation:{state:'available',evidence:'worker_ready',checked_at:now-1},
  funding:{free_slots:1,funded:2,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]},...more}) as Worker
const reading=(bps:number)=>({kind:'observed',limit:10000,remaining:bps,used:10000-bps,observed_at:now-40,observed_remaining_bps:bps,reset_at:now+90000,expires_at:null,
  valid_until:now+800,expired:false,error:null}) as unknown as Reading
/** A job with a call that `worker` has, or one whose checks run if there is no call. */
const job=(id:string,worker:string,calling=true)=>({id,run:'q-'+id,pool_sha256:'b'.repeat(64),status:'running',writer:worker,units:1,handoffs:0,priority:0,updated_at:now-60,submitted_ns:0,
  calling:calling?{workers:[worker],role:'writer',step:2,at:now-60}:null}) as unknown as Job

/** How often a list was drawn, as it asks for dates each time. */
async function countDates(page:Page){
  await page.addInitScript(()=>{
    const w=window as unknown as {drawn:number},say=Date.prototype.toLocaleString
    w.drawn=0;Date.prototype.toLocaleString=function(...how:[]){w.drawn++;return say.apply(this,how)}
  })
  return ()=>page.evaluate(()=>(window as unknown as {drawn:number}).drawn)
}
/** Starts the app on this fleet. What it returns is what the page asked so far. */
async function boot(page:Page,change:(s:Snapshot)=>void=()=>{},theme='light',outside:Outside[]=[],cloudFeed:{on:boolean;reported_cloud?:unknown;respond?:(on:boolean|undefined)=>unknown}={on:true},autoRefresh=false){
  const asked:Operation[]=[],probe:{wait?:Promise<void>}={}
  // What the engine says counts for half a minute, and `now` can be older than that when the turn of a
  // test comes. So it is as new as the clock of this page.
  const as_of=await page.evaluate(()=>Math.floor(Date.now()/1000))
  const snapshot={pool_sha256:'b'.repeat(64),as_of,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    collectors:{},disabled_workers:{},mix:{calls:{}},actions:{},eligible_actions:{},groups:{},
    windows:{'claude-week':reading(5400),'codex-primary':reading(0)},
    workers:{claude:agent('claude',{windows:['claude-week']}),grok:agent('grok'),codex:agent('codex',{windows:['codex-primary']}),sonnet:agent('claude',{windows:['claude-week']})},
    queue:{counts:{running:3},all_counts:{},units:0,consumer_active:true,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,
      jobs:[job('first','claude'),job('second','grok'),job('third','grok',false)]}} as unknown as Snapshot
  change(snapshot)
  await page.exposeFunction('lookFixture',async(frame:{request:Operation})=>{
    const r=frame.request
    asked.push(r)
    if(r.op==='bootstrap')return {name:'Demo factory',file:'/test/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:true,autoRefresh}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='outside')return cloudFeed.respond?cloudFeed.respond(r.on):{...cloudFeed,sessions:outside}
    if(r.op==='activity')return {as_of:now,since:0,runs:[],unreadable:0,truncated:false,hands_stopped:false}
    if(r.op==='snapshot'&&r.refresh&&probe.wait)await probe.wait
    if(r.op==='snapshot')return {...snapshot,queue:{...snapshot.queue,jobs:snapshot.queue.jobs.filter(j=>!['verified','failed','unanswered'].includes(j.status)||j.updated_at>=(r.since??0))}}
    if(r.op==='trace')return []
    if(r.op==='compute')return {version:1,as_of:now,pool_sha256:'b'.repeat(64),machines:{}}
    return null
  })
  await page.addInitScript(theme=>{
    localStorage.setItem('theme',theme)
    const shell=window as unknown as {lookFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.lookFixture(frame)}})
  },theme)
  await page.goto('/')
  await expect(home(page)).toBeVisible()
  return {snapshot,asked,probe,times:(op:string)=>asked.filter(x=>x.op===op).length}
}
const beads=(page:Page)=>home(page).getByRole('button')
const beside=(page:Page)=>page.getByRole('list',{name:'Agents beside it'}).getByRole('button')
/** Whether a bead is somewhere else after some steps. */
const moves=(page:Page)=>page.evaluate(async()=>{
  const at=()=>[...document.querySelectorAll<HTMLElement>('.bead')].map(b=>b.style.translate).join(),before=at()
  await new Promise(done=>setTimeout(done,400))
  return at()!==before
})

test('looking up every agent reads each call once per snapshot',()=>{
  for(const n of [10,100,1000]){
    let reads=0
    const jobs=Array.from({length:n},(_,i)=>{
      const j=job('job-'+i,'agent-'+i),workers=j.calling!.workers
      j.calling={...j.calling!,get workers(){reads++;return workers}}
      return j
    })
    const s={pool_sha256:jobs[0].pool_sha256,queue:{jobs}} as Snapshot
    expect(jobs.map(j=>jobsOf(s,j.writer!).map(x=>x.id))).toEqual(jobs.map(j=>[j.id]))
    expect(reads).toBe(n)
  }
})

test('who works is a bead on the loop, who could stands beside it, and both lead there',async({page})=>{
  await boot(page)
  // One agent with two jobs is there twice, also while the checks of a job run.
  await expect(beads(page)).toHaveCount(3)
  expect(await beads(page).evaluateAll(all=>all.map(b=>b.getAttribute('aria-label')))).toEqual(
    expect.arrayContaining(['Claude, first. Show its steps','Grok, second. Show its steps','Grok, third, running checks. Show its steps']))
  await expect(beside(page)).toHaveCount(2)
  // The thread around an agent is as long as what is left, and an empty one has none.
  await expect(beside(page).and(page.getByLabel(/^Claude Sonnet, .*54% left$/)).locator('.left')).toHaveAttribute('stroke-dasharray','54 100')
  await expect(beside(page).and(page.getByLabel(/^Codex, .*0% left$/)).locator('.left')).toHaveCount(0)
  await beads(page).and(page.getByLabel(/^Claude, first/)).click()
  await expect(page.getByRole('dialog',{name:'first'}).getByRole('button',{name:'Trace'})).toHaveAttribute('aria-pressed','true')
  await page.keyboard.press('Escape')
  await beside(page).and(page.getByLabel(/^Codex/)).click()
  await expect(page.getByRole('dialog',{name:'Codex'})).toBeVisible()
})

test('a bead whose job is done shrinks before it leaves',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  const {snapshot}=await boot(page)
  await expect(beads(page)).toHaveCount(3)
  snapshot.queue.jobs=[]
  snapshot.queue.consumer_active=false
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(page.locator('.loopTrack .bead.leaving')).toHaveCount(3)
  await expect(page.locator('.loopTrack .bead.leaving')).toHaveCount(0)
  await expect(beads(page)).toHaveCount(0)
})

test('the loop keeps the tool marks when agents start, even when their models differ',async({page})=>{
  const {snapshot:s}=await boot(page,s=>{
    s.workers.claude=agent('claude',{provider:'claude',model:'Opus 5.6',uses:{words:'Opus 5.6 high',name:'Opus 5.6',effort:'high',mark:'claude',exact:true,fast:false,from:{model:'tool'}}})
    s.workers.codex=agent('codex',{provider:'codex',model:'GPT-6.3-Astra',uses:{words:'GPT-6.3-Astra extra high',name:'GPT-6.3-Astra',effort:'xhigh',mark:'openai',exact:true,fast:false,from:{model:'tool'}}})
    s.accounts=[
      {id:'claude',name:'Claude subscription',kind:'Subscription',mark:'claude-code',state:'ready',groups:[],workers:['claude'],limits:[]},
      {id:'codex',name:'Codex subscription',kind:'Subscription',mark:'codex',state:'ready',groups:[],workers:['codex'],limits:[]},
    ]
    s.queue.jobs=[]
  })
  const marks=(buttons:ReturnType<typeof beads>)=>buttons.locator('img[data-brand]')
  await expect(marks(beside(page).and(page.getByRole('button',{name:/^Claude subscription/})))).toHaveAttribute('data-brand','claude-code')
  await expect(marks(beside(page).and(page.getByRole('button',{name:/^Codex subscription/})))).toHaveAttribute('data-brand','codex')
  const next=async(all:Job[])=>{s.queue.jobs=all;await page.getByRole('button',{name:'Refresh usage and probes'}).click()}
  await next([job('first','claude'),job('second','codex')])
  await expect(marks(beads(page))).toHaveCount(2)
  await expect(marks(beads(page).and(page.getByRole('button',{name:'Claude Code (Opus 5.6 high), first. Show its steps',exact:true})))).toHaveAttribute('data-brand','claude-code')
  await expect(marks(beads(page).and(page.getByRole('button',{name:'Codex (GPT-6.3-Astra extra high), second. Show its steps',exact:true})))).toHaveAttribute('data-brand','codex')
  await next(Array.from({length:12},(_,i)=>job('job-'+i,i%2?'codex':'claude')))
  await expect(beads(page)).toHaveText(['6','6'])
  await expect(marks(beads(page).and(page.getByRole('button',{name:'Claude Code (Opus 5.6 high): 6 jobs. Show them in Live',exact:true})))).toHaveAttribute('data-brand','claude-code')
  await expect(marks(beads(page).and(page.getByRole('button',{name:'Codex (GPT-6.3-Astra extra high): 6 jobs. Show them in Live',exact:true})))).toHaveAttribute('data-brand','codex')
  // Even without a bound account the idle ring names the same tool and model.
  s.accounts=[]
  await next([])
  await expect(marks(beside(page).and(page.getByRole('button',{name:/^Claude Code \(Opus 5\.6 high\), /})))).toHaveAttribute('data-brand','claude-code')
  await expect(marks(beside(page).and(page.getByRole('button',{name:/^Codex \(GPT-6\.3-Astra extra high\), /})))).toHaveAttribute('data-brand','codex')
})

test('the rings name the accounts, what is left and when it resets',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  await boot(page,s=>{
    s.workers['sonnet-two']=agent('claude',{windows:['claude-week']})
    s.workers.api=agent('api',{provider:'claude-console',billing:'credit',model:'Opus 5.6'})
    s.workers.openai=agent('openai',{account:'OpenAI organization',provider:'codex',billing:'credit',model:'GPT-6.3-Astra'})
    s.accounts=[
      {id:'claude',name:'Claude subscription',kind:'Subscription',mark:'claude-code',state:'ready',groups:['claude'],workers:['claude','sonnet','sonnet-two'],limits:[
        {id:'claude-short',name:'5 hours',state:'current',percent_left:80,resets_at:now+10900},
        {id:'claude-week',name:'Weekly',state:'current',percent_left:54,resets_at:now+176500,tightest:true}]},
      {id:'anthropic',name:'Anthropic organization',kind:'Organization',mark:'anthropic',state:'ready',groups:['api'],workers:['api'],limits:[
        {id:'anthropic-grant',name:'Credit',state:'current',percent_left:64,dollars_left:192,dollars:300,tightest:true}]},
      {id:'openai',name:'OpenAI organization',kind:'Organization',mark:'openai',state:'blocked',groups:['openai'],workers:['openai'],limits:[
        {id:'openai-grant',name:'Credit',state:'blocked',percent_left:0,dollars_left:0,tightest:true}]},
    ]
  })
  await expect(beside(page)).toHaveCount(4)
  const plan=beside(page).and(page.getByRole('button',{name:/^Claude subscription, ready, Weekly: 54% left, resets in 2d 1h, 5 hours: 80% left, resets in 3h/}))
  await expect(plan.locator('img')).toHaveAttribute('data-brand','claude-code')
  await expect(plan.locator('.left').first()).toHaveAttribute('stroke-dasharray','54 100')
  await expect(plan.locator('.left').last()).toHaveAttribute('stroke-dasharray','80 100')
  const credit=beside(page).and(page.getByRole('button',{name:'Anthropic organization, ready, $192 left',exact:true}))
  await expect(credit.locator('img')).toHaveAttribute('data-brand','anthropic')
  await expect(credit.locator('.left')).toHaveAttribute('stroke-dasharray','64 100')
  await credit.hover()
  await expect(page.getByRole('tooltip')).toContainText('Anthropic organization')
  await expect(page.getByRole('tooltip')).toContainText('$192 left')
  const blocked=beside(page).and(page.getByRole('button',{name:'OpenAI organization, blocked, last read $0 left',exact:true}))
  await expect(blocked.locator('img')).toHaveAttribute('data-brand','openai')
  await expect(blocked.locator('.left')).toHaveCount(0)
  await expect(blocked.locator('circle.unread')).toHaveCount(1)
})

// Leave the live request open while Home's normal queue read arrives.
async function pendingUsage(page:Page,auto=false){
  await page.clock.setFixedTime(now*1000)
  const {snapshot:s,probe,asked}=await boot(page,s=>{
    s.workers={codex:agent('codex'),glm:agent('glm',{account:'GLM'}),agy:agent('agy',{account:'Antigravity'})}
    s.queue.jobs=[job('check-receipt','codex')];s.queue.counts={running:1}
    s.accounts=['glm','agy'].map((id,i)=>({id,name:i?'Antigravity':'GLM',kind:'Subscription',mark:i?'antigravity':'zai',state:'ready',workers:[id],groups:[id],
      limits:[{id:id+'-short',name:'5 hours',state:'current',percent_left:i?60:72,read_at:now-59,resets_at:now+900,tightest:true},
        {id:id+'-week',name:'Weekly',state:'current',percent_left:i?90:85,read_at:now-59,resets_at:now+7200}]}))
  },'light',[],{on:true},auto)
  const refresh=page.getByRole('button',{name:'Refresh usage and probes'})
  const glm=beside(page).and(page.getByRole('button',{name:/^GLM,/})),agy=beside(page).and(page.getByRole('button',{name:/^Antigravity,/}))
  await expect(glm.locator('.left')).toHaveCount(2)
  const probes=()=>asked.filter(r=>r.op==='snapshot'&&r.refresh).length
  // With automatic checks on, let the startup probe finish and reach the next tick.
  if(auto){await expect.poll(probes).toBe(1);await expect(refresh).toBeEnabled()}
  let finish!:()=>void,fail!:(e:Error)=>void
  probe.wait=new Promise<void>((resolve,reject)=>{finish=resolve;fail=reject})
  if(!auto){await refresh.click();await expect.poll(probes).toBe(1)}
  for(const a of s.accounts!){
    a.state='old'
    for(const l of a.limits)l.state='old'
  }
  const read=async(at:number)=>{
    s.as_of=at
    await page.clock.setFixedTime(at*1000)
    await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')))
  }
  await read(now+(auto?60:1))
  if(auto)await expect.poll(probes).toBe(2)
  await expect(glm).toHaveAccessibleName(/last read 72% left; current limit unknown/)
  return {s,refresh,glm,agy,read,finish,fail,probes}
}

test('Home retains the exact last readings while usage updates and replaces them on completion',async({page})=>{
  const {s,refresh,glm,agy,read,finish,probes}=await pendingUsage(page)
  const caption=page.getByText('Updating usage (last readings)')
  await expect(caption).toBeVisible()
  await expect(refresh).toBeDisabled()
  await expect(glm).toHaveAccessibleName(/Updating usage/)
  await expect(glm.locator('.left').first()).toHaveAttribute('stroke-dasharray','72 100')
  await expect(glm.locator('.left').last()).toHaveAttribute('stroke-dasharray','85 100')
  const [a,b]=s.accounts!
  b.id='different-account'
  a.limits[1].id='different-window'
  await read(now+2)
  await expect(agy.locator('.left')).toHaveCount(0)
  await expect(glm.locator('.left')).toHaveCount(1)
  await expect(glm.locator('.left')).toHaveAttribute('stroke-dasharray','72 100')
  s.live=true;a.state='ready'
  Object.assign(a.limits[0],{state:'current',percent_left:54,read_at:now+2})
  finish()
  await expect(refresh).toBeEnabled()
  await expect(glm.locator('.left')).toHaveAttribute('stroke-dasharray','54 100')
  await expect(glm).not.toHaveAccessibleName(/Updating usage/)
  await expect(caption).toHaveCount(0)
  expect(probes()).toBe(1)
})

test('Home keeps matching last readings when jobs start and finish during refresh',async({page})=>{
  const {s,refresh,glm,agy,read,finish}=await pendingUsage(page)
  const caption=page.getByText('Updating usage (last readings)'),short=s.accounts![1].limits[0]
  s.queue.jobs.push(job('first','glm'),job('second','agy'));s.queue.counts.running=3
  // Both accounts move onto the loop. One reading fails while its ring is away.
  short.tried_at=now+1
  await read(now+2)
  await expect(beads(page)).toHaveCount(3)
  await expect(beside(page)).toHaveCount(0)
  await expect(caption).toHaveCount(0)
  s.queue.jobs.length=1;s.queue.counts.running=1
  delete short.tried_at
  await read(now+3)
  await expect(glm.locator('.left').first()).toHaveAttribute('stroke-dasharray','72 100')
  await expect(glm.locator('.left').last()).toHaveAttribute('stroke-dasharray','85 100')
  await expect(glm).toHaveAccessibleName(/last read 72% left; current limit unknown.*Updating usage/)
  await expect(agy.locator('.unread')).toHaveCount(1)
  await expect(agy.locator('.left')).toHaveAttribute('stroke-dasharray','90 100')
  await expect(caption).toBeVisible()
  finish()
  await expect(refresh).toBeEnabled()
  await expect(beside(page).locator('.left')).toHaveCount(0)
  await expect(caption).toHaveCount(0)
})

test('Home drops pending rings on missing readings, a failed collector, reset and a failed refresh',async({page})=>{
  const {s,refresh,glm,agy,read,fail}=await pendingUsage(page)
  await expect(beside(page).locator('.left')).toHaveCount(4)
  const [a,b]=s.accounts!
  a.limits[1].state='unread';delete a.limits[1].percent_left
  b.limits[0].tried_at=now+1
  await read(now+2)
  await expect(glm.locator('.left')).toHaveCount(1)
  await expect(agy.locator('.left')).toHaveCount(1)
  await expect(glm.locator('.left')).toHaveAttribute('stroke-dasharray','72 100')
  await expect(agy.locator('.left')).toHaveAttribute('stroke-dasharray','90 100')
  await read(now+900)
  await expect(glm.locator('.left')).toHaveCount(0)
  await expect(agy.locator('.left')).toHaveCount(1)
  fail(new Error('Synthetic usage read failure'))
  await expect(refresh).toBeEnabled()
  await expect(agy.locator('.left')).toHaveCount(0)
  await expect(agy).not.toHaveAccessibleName(/Updating usage/)
})

test('Home drops changed samples and never carries an automatic refresh into another pool',async({page})=>{
  const {s,glm,agy,read,finish}=await pendingUsage(page,true)
  await expect(beside(page).locator('.left')).toHaveCount(4)
  const [a,b]=s.accounts!
  a.limits[0].percent_left=80;a.limits[1].read_at=now
  b.limits[0].resets_at=now+3600
  await read(now+61)
  await expect(glm.locator('.left')).toHaveCount(0)
  await expect(agy.locator('.left')).toHaveAttribute('stroke-dasharray','90 100')
  s.pool_sha256='c'.repeat(64)
  await read(now+62)
  await expect(agy.locator('.left')).toHaveCount(0)
  finish()
})

test('Home keeps the whole stroke of full, partial, empty and unknown limits inside its rings',async({page})=>{
  await page.setViewportSize({width:1920,height:1080})
  await boot(page,s=>{
    s.workers={};s.queue.jobs=[];s.queue.counts={};s.queue.consumer_active=false
    const names=['GLM','Antigravity','Gemini','Codex','Claude Code','Grok']
    s.accounts=names.map((name,i)=>{
      const id='waiting-'+i
      s.workers[id]=agent(id,{account:name})
      return {id,name,mark:['zai','antigravity','gemini','codex','claude-code','grok'][i],kind:'Subscription',state:'ready',workers:[id],groups:[id],
        limits:[[100,100],[100,37],[0,0],[55],[100],[51,83]][i].map((percent_left,j)=>({
          id:id+'-'+j,name:j?'Weekly':'5 hours',percent_left,tightest:!j,state:i===5?j?'unread':'old':'current'}))}
    })
  })
  const rings=beside(page).locator('.ringThread')
  await expect(rings).toHaveCount(6)
  await expect(rings.locator('.left[stroke-dasharray="100 100"]')).toHaveCount(4)
  await expect(rings.locator('.unread')).toHaveCount(2)
  await expect(rings.locator('.left')).toHaveCount(6)
  await expect(page.getByRole('group',{name:'Current activity'})).toHaveCount(0)
  for(const width of [1920,320]){
    await page.setViewportSize({width,height:1080})
    const paint=await rings.locator('circle').evaluateAll(els=>els.map(e=>{
      const c=e as SVGCircleElement, m=c.getScreenCTM()!,box=c.ownerSVGElement!.getBoundingClientRect()
      const center=new DOMPoint(c.cx.baseVal.value,c.cy.baseVal.value).matrixTransform(m)
      const style=getComputedStyle(c),stroke=parseFloat(style.strokeWidth)
      const radius=(c.r.baseVal.value+stroke/2)*Math.hypot(m.a,m.b)
      return {visible:stroke>0&&style.stroke!=='none',gap:Math.min(center.x-box.left,box.right-center.x,center.y-box.top,box.bottom-center.y)-radius}
    }))
    expect(paint.every(p=>p.visible)).toBe(true)
    expect(Math.min(...paint.map(p=>p.gap))).toBeGreaterThan(0)
  }
})

test('Home activity squares cover the full ordered list before and after expanding it',async({page})=>{
  await page.setViewportSize({width:1920,height:1080})
  const ids=['claude','codex','grok'],jobs=Array.from({length:12},(_,i)=>{
    const j=job('task-'+i,ids[i%3])
    j.calling!.at=now-60*(12-i)
    return j
  })
  const {snapshot}=await boot(page,s=>{
    for(const id of ids)s.workers[id]=agent(id,{provider:id})
    s.queue.jobs=[...jobs,jobs[0]].reverse();s.queue.counts={running:12}
  })
  await expect(page.getByRole('complementary',{name:'Leader'})).toBeVisible()
  const work=page.getByRole('region',{name:'Working now'}),rows=work.getByRole('listitem')
  const strip=work.getByRole('group',{name:'Current activity'}),squares=strip.getByRole('img')
  await expect(work).toContainText('6 of 12')
  await expect(rows).toHaveCount(6)
  await expect(squares).toHaveCount(12)
  await expect(strip).toContainText('12 observed work entries')
  expect(await squares.evaluateAll(els=>els.map(e=>e.querySelector('img')?.dataset.brand))).toEqual(jobs.map((_,i)=>['claude-code','codex','grok'][i%3]))
  for(const [i,j] of jobs.entries())await expect(squares.nth(i)).toHaveAccessibleName(new RegExp(j.id+'$'))
  for(const width of [1920,390,320]){
    await page.setViewportSize({width,height:1080})
    const area=(await strip.boundingBox())!
    expect(area.y+area.height).toBeLessThanOrEqual((await rows.first().boundingBox())!.y)
    expect(await strip.evaluate(e=>e.scrollWidth-e.clientWidth)).toBe(0)
    expect(await page.evaluate(()=>document.documentElement.scrollWidth-window.innerWidth)).toBe(0)
  }
  await work.getByRole('button',{name:'View all in Live'}).focus()
  await page.keyboard.press('Tab')
  await expect(rows.first().locator('.nowCall')).toBeFocused()
  const more=work.getByRole('button',{name:'Show all 12 work entries'})
  await more.press('Enter')
  await expect(rows).toHaveCount(12)
  await expect(squares).toHaveCount(12)
  await expect(work.getByRole('button',{name:'Show fewer work entries'})).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(more).toBeFocused()
  // A large queue must leave room for the rows themselves.
  snapshot.queue.jobs=Array.from({length:300},(_,i)=>job('change-'+i,ids[i%3]))
  snapshot.queue.counts={running:300}
  await page.setViewportSize({width:1440,height:930})
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(work).toContainText('6 of 300')
  await expect(squares).toHaveCount(24)
  await expect(strip).toContainText('300 observed work entries (first 24 shown)')
})

test('Home names observed tools beyond 24 squares separately from unverified reports',async({page})=>{
  const ids=[...Array<string>(24).fill('codex'),'agy','glm','devin','devin']
  const outside:Outside={tool:'Claude Code',mark:'claude-code',folder:'example',since:now-60,seen:now,agents:1,working:true}
  await page.clock.setFixedTime(now*1000)
  await boot(page,s=>{
    for(const id of new Set(ids))s.workers[id]=agent(id,{provider:id})
    s.queue.jobs=ids.map((id,i)=>{const j=job('entry-'+i,id);j.calling!.at=now-120+i;return j})
    s.queue.counts={running:ids.length}
  },'light',[outside])
  const strip=page.getByRole('group',{name:'Current activity'}),entries=strip.locator('figure').first()
  await expect(entries.getByRole('img')).toHaveCount(24)
  await expect(entries.locator('[data-thread=codex]')).toHaveCount(24)
  await expect(entries).toHaveText('28 observed work entries (first 24 shown). Also Antigravity, GLM, and Devin.')
  await expect(strip.locator('.unverified')).toHaveText('1 unverified report')
  await page.setViewportSize({width:320,height:740})
  expect(await strip.evaluate(e=>e.scrollWidth-e.clientWidth)).toBe(0)
})

test('reported persistent work stays in evidence, not the live work loop',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  const {snapshot}=await boot(page,s=>{
    s.workers={};s.windows={};s.queue.jobs=[];s.queue.consumer_active=false
    s.accounts=[
      {id:'duet',name:'Claude Duet',kind:'Persistent agent',mark:'claude-duet',state:'ready',groups:[],workers:[],limits:[],
        teammate:{kind:'claude-duet',state:'working',seen:'Pushed a fix to #17',seen_at:s.as_of-8*3600,open:[{number:17,title:'Reported fix',url:'https://github.com/example/repo/pull/17'}]}},
      {id:'dot',name:'OpenAI Dot',kind:'Persistent agent',mark:'chatgpt-dot',state:'no_limit',groups:[],workers:[],limits:[],
        teammate:{kind:'chatgpt-dot',state:'idle',open:[]}},
    ]
  })
  await expect(page.getByRole('heading',{name:'Reported activity',level:1})).toBeVisible()
  const evidence=page.getByRole('region',{name:'Persistent agent evidence'})
  await expect(evidence).toContainText('Claude Duet')
  await expect(evidence).toContainText('Recent reported work')
  await expect(evidence).toContainText('Live session, model and entitlement are unconfirmed.')
  await expect(evidence).not.toContainText('OpenAI Dot')
  await expect(beads(page)).toHaveCount(0)
  await expect(page.locator('.bead.free')).toHaveCount(1)
  await expect.poll(()=>moves(page)).toBe(false)
  // A real queue-backed call, not a configured persistent account, still gets a bead.
  snapshot.workers=Object.fromEntries(['chatgpt-dot','claude-duet','instinct'].map(id=>[id,agent(id,{provider:id,uses:{words:'Model',name:'Model',mark:'openai',exact:true,fast:false,from:{model:'tool'}}})]))
  snapshot.queue.jobs=['chatgpt-dot','claude-duet','instinct'].map(id=>job('actual-'+id+'-call',id))
  snapshot.queue.consumer_active=true
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(beads(page)).toHaveCount(3)
  for(const [id,name] of [['chatgpt-dot','OpenAI Dot'],['claude-duet','Claude Duet'],['instinct','Instinct']]){
    const bead=beads(page).and(page.locator('[title$="actual-'+id+'-call"]'))
    await expect(bead).toHaveAccessibleName(name+' (Model), actual-'+id+'-call. Show its steps')
    await expect(bead.locator('img')).toHaveAttribute('data-brand',id)
  }
  await expect(evidence).toContainText('Claude Duet')
})

test('persistent agent evidence uses known marks and a generic fallback without claiming live work',async({page})=>{
  await boot(page,s=>{
    const report=(id:string,name:string,mark?:string):Account=>({id,name,mark,kind:'Persistent agent',state:'no_limit',groups:[],workers:[],limits:[],
      teammate:{kind:id,state:'working',seen_at:s.as_of-120,open:[{number:1,title:'Reported change',url:'https://github.com/example/repo/pull/1'}]}})
    s.workers={};s.windows={};s.queue.jobs=[];s.queue.consumer_active=false
    s.accounts=[report('dot','OpenAI Dot','chatgpt-dot'),report('duet','Claude Duet','claude-duet'),report('unknown','Other agent','unrecognized-mark')]
  })
  const evidence=page.getByRole('region',{name:'Persistent agent evidence'})
  for(const [name,mark] of [['OpenAI Dot','chatgpt-dot'],['Claude Duet','claude-duet']]){
    const row=evidence.getByRole('listitem').filter({hasText:name})
    await expect(row.locator('img')).toHaveAttribute('data-brand',mark)
    await expect(row.locator('img')).toHaveAttribute('alt','')
    await expect(row).toContainText('Recent reported work')
  }
  const other=evidence.getByRole('listitem').filter({hasText:'Other agent'})
  await expect(other.locator('svg.spoolBrand')).toHaveAttribute('aria-hidden','true')
  await expect(other.locator('img')).toHaveCount(0)
  await expect(evidence).toContainText('Live session, model and entitlement are unconfirmed.')
  await expect(beads(page)).toHaveCount(0)
})

test('Home uses the same fresh persistent evidence for its headline, loop and waiting state',async({page})=>{
  await page.clock.install({time:now*1000})
  const mate=(id:string,seen_at:number,more:Partial<NonNullable<Account['teammate']>>={}):Account=>({
    id,name:id,kind:'Persistent agent',mark:'chatgpt-dot',state:'no_limit',groups:[],workers:[],limits:[],
    teammate:{kind:'chatgpt-dot',state:'working',seen_at,open:[{number:1,title:'Reported work',url:'https://github.com/example/repo/pull/1'}],...more}
  })
  const {snapshot}=await boot(page,s=>{
    s.workers={};s.windows={};s.queue.consumer_active=false
    s.queue.jobs=[{...job('blocked-route','none',false),status:'blocked',reason:'no_eligible_route',writer:null} as Job];s.queue.counts={blocked:1}
    s.accounts=[mate('recent',now-86398),mate('old',now-86401),mate('failed',now-10,{failed:'read failed'}),
      mate('future',now+3600),mate('no open work',now-10,{open:[]})]
  })
  const hero=page.locator('.intro.hero'),rings=page.getByRole('list',{name:'Reported persistent agents'})
  const evidence=page.getByRole('region',{name:'Persistent agent evidence'})
  await expect(hero.getByRole('heading',{level:1})).toHaveText('Reported activity')
  await expect(hero).toContainText('1 persistent agent with recent reported evidence')
  await expect(hero).toContainText('4 persistent agents with unconfirmed activity')
  await expect(rings.getByRole('button')).toHaveCount(1)
  await expect(evidence.getByRole('listitem')).toHaveCount(5)
  // No provider refresh is required for the old evidence to expire.
  await page.clock.fastForward(5000)
  await expect(hero.getByRole('heading',{level:1})).toHaveText('1 job waiting')
  await expect(hero).toContainText('5 persistent agents with unconfirmed activity')
  await expect(rings).toHaveCount(0)
  await expect(evidence.getByRole('listitem')).toHaveCount(5)
  await expect(evidence).toContainText('Current status not confirmed')
  await expect(page.getByRole('region',{name:'Working now'})).toHaveCount(0)
  // With no queue work, old evidence is still not a report of current activity.
  snapshot.queue.jobs=[];snapshot.queue.counts={}
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(hero.getByRole('heading',{level:1})).toHaveText('Persistent activity unconfirmed')
  await expect(evidence.getByRole('listitem')).toHaveCount(5)
})

test('only fresh owner-local activity reports move persistent marks, separately from jobs',async({page})=>{
  await page.clock.install({time:now*1000})
  const report={source:'owner_local' as const,at:now-5,until:now+115}
  const mate=(id:string,name:string,mark:string,activity?:NonNullable<Account['teammate']>['activity']):Account=>({id,name,kind:'Persistent agent',mark,state:'no_limit',groups:[],workers:[],limits:[],teammate:{kind:mark,state:'unseen',open:[],activity}})
  const {snapshot}=await boot(page,s=>{
    s.workers={};s.windows={};s.queue.jobs=[];s.queue.consumer_active=false;s.queue.counts={}
    s.accounts=[mate('dot','OpenAI Dot','chatgpt-dot',report),mate('instinct','Instinct','instinct',report),
      mate('expired','Expired','grok',{...report,at:now-120,until:now}),mate('future','Future','grok',{...report,at:now+3600,until:now+3720}),
      mate('bad','Bad TTL','grok',{...report,until:now+500}),mate('duet','Claude Duet','claude-duet')]
    s.accounts[5].teammate={kind:'claude-duet',state:'working',seen_at:now-10,open:[{number:1,title:'Historical evidence',url:'https://github.com/example/repo/pull/1'}]}
  })
  const account=snapshot.accounts![0]
  expect(resting(account)).toBe(true) // no new capacity or eligibility
  expect(appearanceResting(account,now)).toBe(false)
  expect(glance({...account,fix:'sign_in'},now,false,0)).toEqual({word:'Sign in'})
  expect(mood({...account,fix:'refresh'},now)).toBe('not looked for yet')
  expect(mateWork({...account,fix:'refresh'},now)).toContain('Owner-local activity report (provider session unverified)')
  await expect(page.getByRole('heading',{name:'Local activity',level:1})).toBeVisible()
  await expect(beads(page)).toHaveCount(2)
  for(const [name,mark] of [['OpenAI Dot','chatgpt-dot'],['Instinct','instinct']]){
    const bead=beads(page).and(page.getByRole('button',{name:name+', working (owner-local activity report; provider session unverified). Show resource pool',exact:true}))
    await expect(bead.locator('img')).toHaveAttribute('data-brand',mark)
    await expect(bead).toHaveClass(/localActivity/)
  }
  const dot=page.locator('[data-account="dot"]')
  await expect(dot).toContainText('Working')
  await expect(dot).toHaveAccessibleName(/owner-local activity report; provider session unverified/)
  await dot.hover()
  await expect(page.getByRole('tooltip')).toContainText('owner-local activity report; provider session unverified')
  await expect(page.locator('[data-account="duet"]')).toContainText('Reported')
  await expect(page.getByText('Dashed marks: owner-local activity reports, not observed jobs.')).toBeVisible()
  await expect(page.getByRole('region',{name:'Persistent agent evidence'})).toContainText('Claude Duet')
  snapshot.accounts![5].teammate!.state='idle'
  snapshot.queue.jobs=[{...job('blocked-route','dot',false),status:'blocked',reason:'no_eligible_route',writer:null} as Job];snapshot.queue.counts={blocked:1}
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(page.getByRole('heading',{name:'Local activity',level:1})).toBeVisible()
  await expect(page.getByRole('region',{name:'Waiting'})).toBeVisible()
  await expect(page.locator('.bead.localActivity')).toHaveCount(2)
  snapshot.workers.dot=agent('dot',{provider:'chatgpt-dot'})
  snapshot.accounts![0].workers=['dot']
  snapshot.queue.jobs=[job('actual-dot','dot')];snapshot.queue.consumer_active=true
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(page.getByRole('heading',{name:'1 work entry',level:1})).toBeVisible()
  await expect(beads(page)).toHaveCount(2)
  await expect(page.locator('.bead.localActivity')).toHaveCount(1)
  await page.clock.fastForward(140000)
  await expect(page.locator('.bead.localActivity')).toHaveCount(0)
  await expect(dot).not.toContainText('Working')
})

test('every bead stays on the thread, on top of it, all the way round',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.clock.install({time:now*1000})
  const {snapshot}=await boot(page)
  const seen=new Set<string>()
  for(let part=0;part<8;part++){
    await expect.poll(async()=>{
      const [on,at]=await page.locator('.bead').evaluateAll(all=>{
        const svg=document.querySelector<SVGSVGElement>('.loopTrack>svg')!,at=all.map(b=>{const {left,top,width,height}=b.getBoundingClientRect();return [left+width/2,top+height/2]})
        return [all.map((b,i)=>{
          const [x,y]=at[i],here=new DOMPoint(x,y).matrixTransform(svg.getScreenCTM()!.inverse())
          // The middle of a bead is at most a unit from the middle of the thread, which is 26 wide.
          const near=[...svg.querySelectorAll<SVGPathElement>('.loopFront,.loopBack')].some(path=>{
            for(let s=0,n=path.getTotalLength();s<=n;s+=.5){const p=path.getPointAtLength(s);if(Math.hypot(p.x-here.x,p.y-here.y)<1)return true}
            return false
          })
          return near&&b.contains(document.elementFromPoint(x,y))
        }),at.join()] as const
      })
      if(on.length===3&&on.every(Boolean))seen.add(at)
      return on
    },{message:'part '+part}).toEqual([true,true,true])
    // Keep the synthetic queue observations current while testing a whole orbit.
    // No real queue reading is promised to remain fresh for a 270s animation.
    for(const ms of [16_875,16_875]){
      await page.clock.fastForward(ms)
      snapshot.as_of=Math.floor(await page.evaluate(()=>Date.now()/1000))
      await page.getByRole('button',{name:'Refresh usage and probes'}).click()
      await expect(beads(page)).toHaveCount(3)
    }
  }
  expect(seen.size).toBe(8)
})

test('the loop moves between old timer ticks and keeps pace after a missed frame',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.clock.install()
  await boot(page)
  const bead=beads(page).first()
  const at=()=>bead.evaluate(b=>{const {x,y}=b.getBoundingClientRect();return [x,y]})
  await expect.poll(async()=>{const before=await at();await page.clock.runFor(48);return at().then(after=>after.join()!==before.join())}).toBe(true)
  await page.clock.pauseAt(await page.evaluate(()=>Date.now()+250))
  const steps=new Set<string>()
  for(let i=0;i<4;i++){
    steps.add((await at()).join())
    await page.clock.runFor(32)
  }
  expect(steps.size).toBe(4)
  const [x,y]=await at()
  await page.clock.fastForward(10_000)
  const [u,v]=await at()
  expect(Math.hypot(x-u,y-v)).toBeGreaterThan(10)
})

test('the loop moves only while agents work and somebody can see it',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await boot(page)
  await expect.poll(()=>moves(page)).toBe(true)
  // Nothing else on Home moves by itself.
  expect(await page.evaluate(()=>document.getAnimations().filter(a=>a.playState==='running').length)).toBe(0)
  // It waits for a hand and for the focus.
  await beads(page).first().hover({force:true})
  await expect.poll(()=>moves(page)).toBe(false)
  await page.mouse.move(5,5)
  await expect.poll(()=>moves(page)).toBe(true)
  await beads(page).first().focus()
  await expect.poll(()=>moves(page)).toBe(false)
  await beads(page).first().blur()
  await expect.poll(()=>moves(page)).toBe(true)
  const hide=(hidden:boolean)=>page.evaluate(hidden=>{Object.defineProperty(document,'hidden',{configurable:true,get:()=>hidden});document.dispatchEvent(new Event('visibilitychange'))},hidden)
  await hide(true)
  expect(await moves(page)).toBe(false)
  await hide(false)
  expect(await moves(page)).toBe(true)
  await page.setViewportSize({width:1440,height:300})
  await page.locator('main').evaluate(el=>el.scrollTo(0,el.scrollHeight))
  await expect.poll(()=>moves(page)).toBe(false)
  await page.locator('main').evaluate(el=>el.scrollTo(0,0))
  await expect.poll(()=>moves(page)).toBe(true)
  await page.emulateMedia({reducedMotion:'reduce'})
  await expect.poll(()=>moves(page)).toBe(false)
})

test('Home begins with what stands still, and a press leads to where its cause is',async({page})=>{
  await boot(page,s=>{s.still=[...stuck]})
  const line=page.getByRole('main').getByRole('status').first()
  // It is the first thing on the page, in the words of the engine, the most expensive one first.
  await expect(page.locator('.view>*').first()).toHaveText(stuck[0].says+'See the loop'+stuck[1].says+'See the agent')
  await expect(line.locator('b')).toHaveText('Nothing landed for 40 minutes')
  await line.getByRole('button',{name:'See the loop'}).click()
  await expect(page.getByRole('heading',{level:1,name:'Improve'})).toBeAttached()
})

test('an agent that gives no answer leads to it',async({page})=>{
  await boot(page,s=>{s.still=[{...stuck[1],key:'grok'}]})
  await page.getByRole('main').getByRole('button',{name:'See the agent'}).click()
  await expect(page.getByRole('searchbox').first()).toHaveValue('grok')
})

test('a shift without a key of its former terminal leads to the agents',async({page})=>{
  const what='The shift goes on without the key MY_API_KEY for 4 minutes'
  await boot(page,s=>{s.still=[{id:'keys-MY_API_KEY-1',kind:'keys',key:'MY_API_KEY',since:now-240,places:0,what,says:what+': it was set only where it first began.'}]})
  await page.getByRole('main').getByRole('button',{name:'See the agents'}).click()
  await expect(page.getByRole('heading',{level:1,name:'Everything'})).toBeAttached()
})

test('a shift that ended without being told to starts again with one press',async({page})=>{
  const what='The shift ended 4 minutes ago',says=what+': nobody told it to, and it left no word. Nothing runs that could start it again. spool queue again does.'
  const {snapshot,asked}=await boot(page,s=>{s.still=[{id:'ended-queue-1',kind:'ended',key:'queue',since:now-240,places:0,what,says}]})
  const line=page.getByRole('main').getByRole('status').first()
  await expect(line).toHaveText(says+'Start it now')
  snapshot.still=undefined
  await line.getByRole('button',{name:'Start it now'}).click()
  await expect(page.getByText('It goes on with the options and the time it had.')).toBeVisible()
  expect(asked.filter(r=>r.op==='control')).toEqual([{op:'control',action:'again'}])
  await expect(page.locator('.still')).toHaveCount(0)
})

test('in search the chosen line stays the same one when a job begins meanwhile',async({page})=>{
  const {snapshot}=await boot(page,s=>{s.queue.jobs=[job('fix-parser-one','claude'),{...job('fix-parser-two','grok'),updated_at:now-90}]})
  await page.getByRole('button',{name:'Search and commands'}).click()
  const field=page.getByLabel('Search views, agents and jobs'),lines=page.getByRole('option'),chosen=page.getByRole('option',{selected:true})
  await field.fill('parser')
  await expect(lines).toHaveCount(2)
  await expect(chosen).toContainText('one')
  snapshot.queue.jobs.push({...job('fix-parser-three','codex'),updated_at:now-30})
  await expect(lines).toHaveCount(3)
  await expect(lines.first()).toContainText('three')
  await expect(chosen).toContainText('one')
  await field.press('ArrowDown')
  await expect(chosen).toContainText('two')
  snapshot.queue.jobs.push({...job('fix-parser-four','codex'),updated_at:now-20})
  await expect(lines).toHaveCount(4)
  await expect(chosen).toContainText('two')
})

test('a job can be cancelled while its agent works, and says so until that has ended',async({page})=>{
  const {snapshot,asked}=await boot(page)
  await visit(page,'Work')
  const row=page.getByRole('row').filter({hasText:'first'}).getByRole('button').first(),sheet=page.getByRole('dialog')
  await row.click()
  snapshot.queue.jobs[0].cancels=true
  await sheet.getByRole('button',{name:'Cancel job'}).click()
  await expect(sheet).toHaveCount(0)
  expect(asked.filter(r=>r.op==='control')).toEqual([{op:'control',action:'cancel',id:'first'}])
  await row.click()
  await expect(sheet.locator('.hint')).toHaveText('It is cancelled once its agent has ended.')
  await expect(sheet.getByRole('button',{name:'Cancel job'})).toHaveCount(0)
})
test('the loop stands still once the queue has stopped',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await boot(page,s=>{s.queue.consumer_active=false})
  await expect(beads(page)).toHaveCount(3)
  expect(await moves(page)).toBe(false)
})

test('Home keeps hosted, local, outside and persistent evidence separate and deduplicated',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  await page.setViewportSize({width:680,height:930})
  const outside=(id:string,more:Partial<Outside>={}):Outside=>({id,tool:'Codex',mark:'codex',folder:'example',since:now-100,seen:now-10,agents:1,working:true,...more})
  const direct=job('local-call','claude')
  const hosted={...job('hosted-call','cloud'),run:'hosted-call',away:{id:41,title:'Hosted work',status:'A session works on it.'}} as unknown as Job
  const persistent=(id:string,name:string,mark:string,seen:number,activity?:NonNullable<Account['teammate']>['activity']):Account=>({id,name,kind:'Persistent agent',mark,state:'no_limit',groups:[],workers:[],limits:[],teammate:{kind:mark,state:'working',seen_at:seen,open:[{number:1,title:'Reported work',url:'https://github.com/example/repo/pull/1'}],activity}})
  const local=persistent('dot','OpenAI Dot','chatgpt-dot',now-1,{source:'owner_local',at:now-5,until:now+115})
  const reported=persistent('duet','Claude Duet','claude-duet',now-10)
  const expired=persistent('old','Old report','instinct',now-86401,{source:'owner_local',at:now-121,until:now-1})
  await boot(page,s=>{
    s.disabled_workers.cloud=agent('cloud',{provider:'claude',target:{kind:'hosted_session',provider:'claude'}} as Partial<Worker>)
    s.queue.jobs=[direct];s.queue.away=[hosted,hosted];s.queue.counts={running:1}
    s.accounts=[local,local,reported,expired]
  },'light',[outside('external'),outside('external'),outside(direct.id),outside('stale',{seen:now-901}),outside('future',{seen:now+1}),outside('idle',{working:false})])
  await expect(page.getByRole('heading',{name:'2 work entries',level:1})).toBeVisible()
  await expect(beads(page)).toHaveCount(5)
  await expect(beads(page).and(page.getByRole('button',{name:/hosted-call, hosted session/}))).toHaveCount(1)
  const external=beads(page).and(page.getByRole('button',{name:/Codex, activity observed outside Spool/}))
  await expect(external).toHaveCount(2) // Exact outside duplicate collapsed; cross-provider ID collision remains separate.
  await expect(external.first().locator('img')).toHaveAttribute('data-brand','codex')
  await expect(external.first()).toHaveClass(/outsideActivity/)
  await expect(page.locator('.bead.localActivity')).toHaveCount(1)
  const recent=page.getByRole('list',{name:'Reported persistent agents'})
  await expect(recent.getByRole('button',{name:/Claude Duet, recent reported evidence; live session unconfirmed/})).toHaveCount(1)
  await expect(recent).not.toContainText('Old report')
  await expect(recent.getByRole('button')).toHaveCount(1)
  const working=page.getByRole('region',{name:'Working now'})
  const strip=working.getByRole('group',{name:'Current activity'}),squares=strip.getByRole('img')
  await expect(squares).toHaveCount(5)
  await expect(squares.nth(2)).toHaveAccessibleName(/OpenAI Dot.*owner-local.*unverified/i)
  await expect(squares.nth(3)).toHaveAccessibleName(/outside Spool.*unverified/)
  await expect(strip).toContainText('2 observed work entries')
  await expect(strip).toContainText('3 unverified reports')
  await expect(working).toContainText('hosted session')
  await expect(working).toContainText('OpenAI Dot')
  await expect(working).toContainText('activity observed outside Spool')
  await expect(working).not.toContainText('Old report')
  await expect(page.getByRole('region',{name:'Persistent agent evidence'})).toContainText('Current status not confirmed')
  await expect.poll(()=>page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true)
})

test('a stale queue does not move the loop, while fresh independent observations remain separate',async({page})=>{
  await page.clock.install({time:now*1000})
  await page.emulateMedia({reducedMotion:'no-preference'})
  const outside:Outside={id:'external',tool:'Codex',mark:'codex',folder:'example',since:now-100,seen:now-10,agents:1,working:true}
  const {snapshot}=await boot(page,s=>{
    s.as_of=now-31
    s.workers.cloud=agent('cloud',{target:{kind:'hosted_session',provider:'claude'}} as Partial<Worker>)
    s.queue.away=[{...job('hosted-old','cloud'),away:{id:41,title:'Hosted work',status:'A session works on it.'}} as unknown as Job]
    s.accounts=[{id:'dot',name:'OpenAI Dot',kind:'Persistent agent',mark:'chatgpt-dot',state:'no_limit',groups:[],workers:[],limits:[],teammate:{kind:'chatgpt-dot',state:'unseen',open:[],activity:{source:'owner_local',at:now-1,until:now+119}}}]
  },'light',[outside])
  const status=page.locator('.systemState'),live=page.getByRole('button',{name:'Live',exact:true})
  await expect(status).toHaveText('Unknown')
  await expect(status.locator('.dot')).toHaveClass('dot warn')
  await expect(live.locator('.badge')).toHaveCount(0)
  await expect(live).toHaveAttribute('title','Live')
  await expect(page.getByRole('heading',{name:'Local activity',level:1})).toBeVisible()
  await expect(beads(page)).toHaveCount(2)
  const last=page.getByRole('region',{name:'Last observed work'})
  await expect(last).toContainText('Current status unknown')
  await expect(last).toContainText('hosted-old')
  await expect(last).toContainText('first')
  await expect(page.getByRole('region',{name:'Working now'})).not.toContainText('hosted-old')
  const current=page.getByRole('group',{name:'Current activity'})
  await expect(current.getByRole('img')).toHaveCount(2)
  await expect(current).toContainText('2 unverified reports')
  await expect(current).not.toContainText('observed work')
  await expect(beads(page).and(page.locator('.outsideActivity'))).toHaveCount(1)
  await page.clock.fastForward(901000)
  await expect(page.getByRole('heading',{name:'Last queue reading',level:1})).toBeVisible()
  await expect(beads(page)).toHaveCount(0)
  await expect.poll(()=>moves(page)).toBe(false)
  await expect(current).toHaveCount(0)
  snapshot.as_of=now+901
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(beads(page)).toHaveCount(4)
  await expect(last).toHaveCount(0)
  await expect(status).toHaveText('Working')
  await expect(live.locator('.badge')).toHaveText('4 at work')
  await page.clock.fastForward(30_000)
  await expect(status).toHaveText('Unknown')
  await expect(live.locator('.badge')).toHaveCount(0)
})

test('a local call leaves the fleet map and loop when its queue reading expires',async({page})=>{
  await page.clock.install({time:now*1000})
  await page.setViewportSize({width:585,height:877})
  // A recently seen idle session must not replace the expired call with a live thread.
  const outside:Outside={id:'external',tool:'Codex',mark:'codex',folder:'example',since:now-100,seen:now-5,agents:0,working:false}
  const {snapshot}=await boot(page,s=>{
    s.workers={codex:agent('codex',{provider:'codex',model:'example'}),grok:agent('grok',{observation:{state:'unavailable',evidence:'worker_unavailable',checked_at:now-1}})}
    s.accounts=[{id:'codex',name:'Codex subscription',kind:'Subscription',mark:'codex',state:'ready',groups:[],workers:['codex'],limits:[]}]
    s.queue.jobs=[job('local-call','codex')];s.queue.counts={running:1}
  },'light',[outside])
  const map=page.getByRole('group',{name:/^Fleet map/}),tool=map.getByRole('button',{name:/^Codex, on This computer/})
  const threads=map.locator('svg g .tpLive'),queue=map.getByRole('button',{name:/^Spool,/})
  await expect(tool).toHaveAccessibleName(/local-call, Working/)
  await expect(threads).toHaveCount(1)
  await expect(beads(page)).toHaveCount(1)
  await page.clock.fastForward(31_000)
  await expect(beads(page)).toHaveCount(0)
  await expect(page.getByRole('region',{name:'Last observed work'})).toContainText('local-call')
  await expect(threads).toHaveCount(0)
  await expect(queue).toHaveText('Unknown')
  await expect(tool).toContainText('Unknown')
  await expect(tool).toHaveAccessibleName(/Activity unconfirmed/)
  await expect(tool).not.toHaveAccessibleName(/local-call|Working/)
  await expect(map.getByRole('button',{name:/Offline/})).toBeVisible()
  await expect(page.getByText('On a call now',{exact:true})).toHaveCount(0)
  await tool.hover()
  await expect(page.getByRole('tooltip')).toContainText('Last queue reading')
  await expect(page.getByRole('tooltip')).not.toContainText('works on')
  outside.working=true
  await page.clock.fastForward(10_000)
  await expect(map.locator('.tpYou')).toHaveCount(1)
  await expect(page.locator('.bead.outsideActivity')).toHaveCount(1)
  await expect(tool.locator('small')).toHaveText('UnknownYou')
  expect(await tool.locator('small').evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true)
  await expect(queue).toHaveText('Unknown')
  snapshot.as_of=now+41
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(map.locator('.tpYou')).toHaveCount(0)
  await expect(threads).toHaveCount(1)
  await expect(tool).toHaveAccessibleName(/local-call, Working/)
  await expect(beads(page)).toHaveCount(2)
})

test('owner-local external cloud reports appear separately from jobs and expire without exposing IDs',async({page})=>{
  await page.clock.install({time:now*1000})
  await page.setViewportSize({width:680,height:930})
  const report=(mark:'codex'|'devin',hex:string,more:Partial<ReportedCloud>={}):ReportedCloud=>({id:mark+':'+hex.repeat(64),tool:mark==='codex'?'Codex':'Devin',mark,source:'owner_local',observed_at:now-1,until:now+119,working:true,...more})
  const codex=report('codex','a'),devin=report('devin','b'),conflict=report('devin','c')
  const invalid=[report('codex','d',{until:now+500}),report('codex','e',{observed_at:now+60,until:now+180}),report('codex','f',{observed_at:now-121,until:now-1}),report('codex','1',{working:false}),report('codex','2',{mark:'devin'}),report('codex','3',{id:'other:'+('3'.repeat(64))}),report('devin','4',{tool:'Codex'}),report('devin','5',{source:'provider' as 'owner_local'}),conflict,{...conflict,working:false}]
  const feed={on:true,reported_cloud:[codex,codex,devin,...invalid] as unknown}
  expect(reportedCloudWorking(feed.reported_cloud,now)).toEqual([codex,devin])
  expect(reportedCloudWorking(undefined,now)).toEqual([])
  const outside:Outside={id:'external',tool:'Codex',mark:'codex',folder:'example',since:now-100,seen:now-10,agents:1,working:true}
  const {snapshot}=await boot(page,s=>{
    s.queue.jobs=[job('local-call','claude')];s.queue.counts={running:1}
    s.workers.cloud=agent('cloud',{target:{kind:'hosted_session',provider:'claude'}} as Partial<Worker>)
    s.queue.away=[{...job('hosted-call','cloud'),away:{id:41,title:'Hosted work',status:'A session works on it.'}} as unknown as Job]
    s.accounts=[{id:'dot',name:'OpenAI Dot',kind:'Persistent agent',mark:'chatgpt-dot',state:'no_limit',groups:[],workers:[],limits:[],teammate:{kind:'chatgpt-dot',state:'unseen',open:[],activity:{source:'owner_local',at:now-1,until:now+119}}}]
  },'light',[outside],feed)
  await expect(page.getByRole('heading',{name:'2 work entries',level:1})).toBeVisible()
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(2)
  const squares=page.getByRole('group',{name:'Current activity'}).getByRole('img',{name:/cloud activity report.*unverified/})
  await expect(squares).toHaveCount(2)
  for(const row of [codex,devin]){
    const name=row.tool+', owner-local external cloud activity report; provider session unverified'
    const badge=page.locator('.bead.cloudActivity').and(page.getByRole('img',{name,exact:true}))
    await expect(badge.locator('img')).toHaveAttribute('data-brand',row.mark)
    await expect(page.getByRole('button',{name,exact:true})).toHaveCount(0)
    await expect(page.getByRole('region',{name:'Working now'})).toContainText(name)
    await expect(page.locator('body')).not.toContainText(row.id)
    await expect(page.locator('[title*="'+row.id+'"],[aria-label*="'+row.id+'"]')).toHaveCount(0)
  }
  await expect(page.getByText('Double-ring marks: 2 owner-local external cloud activity reports. Provider sessions unverified; not observed jobs.')).toBeVisible()
  await expect(page.locator('.bead.localActivity')).toHaveCount(1)
  await expect(page.locator('.bead.outsideActivity')).toHaveCount(1)
  await expect.poll(()=>page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true)
  // Off suppresses even a stale returned field; legacy engine responses omit it.
  feed.on=false
  await page.clock.fastForward(10_000)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(0)
  feed.on=true;feed.reported_cloud=undefined
  await page.clock.fastForward(10_000)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(0)
  // A fresh assertion following the off observation may appear; old assertions may not.
  const freshAt=Math.floor(await page.evaluate(()=>Date.now()/1000))+1
  feed.reported_cloud=[codex,devin].map(r=>({...r,observed_at:freshAt,until:freshAt+120}))
  await page.clock.fastForward(10_000)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(2)
  await page.clock.fastForward(121_000)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(0)
  await expect(page.getByRole('region',{name:'Working now'})).not.toContainText('owner-local external cloud activity report')
  await expect(squares).toHaveCount(0)
  snapshot.as_of=Math.floor(await page.evaluate(()=>Date.now()/1000))
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(page.getByRole('heading',{name:'2 work entries',level:1})).toBeVisible()
})

test('switching outside observations off clears cloud reports before a delayed poll or switch returns',async({page})=>{
  await page.clock.install({time:now*1000})
  const old:ReportedCloud={id:'devin:'+('a'.repeat(64)),tool:'Devin',mark:'devin',source:'owner_local',observed_at:now-2,until:now+118,working:true}
  let delayPoll=false,startedPoll=false,startedOff=false,releasePoll=()=>{},releaseOff=()=>{},on=true,rows=[old]
  const feed={on:true,respond:(w:boolean|undefined)=>{
    if(w===undefined&&delayPoll){delayPoll=false;startedPoll=true;return new Promise(done=>{releasePoll=()=>done({on:true,sessions:[],reported_cloud:[old]})})}
    if(w===false){startedOff=true;return new Promise(done=>{releaseOff=()=>{on=false;done({on:false,sessions:[],reported_cloud:[]})}})}
    if(w===true)on=true
    return {on,sessions:[],reported_cloud:rows}
  }}
  await boot(page,()=>{},'light',[],feed)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(1)
  await visit(page,'Settings')
  const box=page.getByRole('checkbox',{name:/^Show what you work on outside Spool/})
  await expect(box).toBeChecked()
  delayPoll=true
  await page.clock.fastForward(10_000)
  await expect.poll(()=>startedPoll).toBe(true)
  await box.click()
  await expect.poll(()=>startedOff).toBe(true)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(0)
  releaseOff()
  await expect(box).not.toBeChecked()
  // Even after off completed, the earlier successful poll cannot restore the bead.
  releasePoll()
  await page.clock.runFor(50)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(0)
  // The on response returns a prior assertion; it is not a fresh observation.
  await box.click()
  await expect(box).toBeChecked()
  await page.keyboard.press('Escape')
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(0)
  const at=Math.floor(await page.evaluate(()=>Date.now()/1000))+1
  rows=[{...old,observed_at:at,until:at+120}]
  await page.clock.fastForward(10_000)
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(1)
})

test('a session in the cloud goes on without the queue, and one that has nothing to do waits for no one',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  const away={...job('improve-main-mean-1','cloud'),run:'improve-main-mean-1',pool_sha256:undefined,away:{id:41,title:'mean: Find one real defect',status:'A session works on it.'}} as unknown as Job
  const {snapshot}=await boot(page,s=>{
    s.workers.cloud=agent('cloud',{target:{kind:'hosted_session',provider:'claude'}} as Partial<Worker>)
    Object.assign(s.queue,{counts:{},jobs:[],away:[away],consumer_active:false})
  })
  await expect(beads(page)).toHaveCount(1)
  expect(await moves(page)).toBe(true)
  await home(page).hover()
  await beads(page).click()
  // Its maker may not have said yet where it is.
  await expect(page.getByRole('dialog',{name:'Improve mean 1'})).toContainText('A session works on it.')
  await expect(page.getByRole('dialog').getByRole('button')).toHaveText([''])
  await page.keyboard.press('Escape')
  snapshot.queue.away=[]
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(page.getByRole('heading',{name:'All at rest',level:1})).toBeVisible()
  await expect(page.getByText('4 agents on 1 computer and 1 agent configured for cloud execution. 4 ready, 1 not checked.')).toBeVisible()
})

test('without an agent Home says once how to start',async({page})=>{
  await boot(page,s=>{s.workers={};s.windows={};s.queue.jobs=[];s.queue.consumer_active=false})
  await expect(page.getByRole('heading',{level:1,name:'No agents yet'})).toBeVisible()
  await expect(page.getByText('Connect an account, or turn one on in Resources.')).toBeVisible()
  await expect(beside(page)).toHaveCount(0)
  await expect(page.getByRole('heading',{name:'Fleet map'})).toHaveCount(0)
  await page.getByRole('button',{name:'Connect an account'}).click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.keyboard.press('Escape')
  // The bead with the plus is a second way for the pointer.
  await page.locator('.bead.free').click()
  await expect(page.getByRole('dialog')).toBeVisible()
})

test('the thread has the dye of the name by day, and at night it is darker than the marks',async({page})=>{
  await boot(page)
  const dye=(theme:string,shade='')=>page.evaluate(([theme,shade])=>{
    Object.assign(document.documentElement.dataset,{theme,shade})
    return ['.loopFront','.loopBack','.ring .left'].map(path=>{const {stroke,strokeOpacity}=getComputedStyle(document.querySelector(path)!);return stroke+' '+strokeOpacity})
  },[theme,shade])
  expect(await dye('light')).toEqual(['rgb(63, 75, 209) 1','rgb(162, 175, 255) 1','rgb(63, 75, 209) 1'])
  for(const shade of ['','dim'])expect(await dye('dark',shade)).toEqual(['rgb(90, 104, 221) 1','rgb(90, 104, 221) 0.42','rgb(90, 104, 221) 1'])
})

test('jobs that can be told apart are a bead each, and more are one bead for each mark with their number',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  const jobs=(n:number,of=['claude','grok','codex'])=>Array.from({length:n},(_,i)=>job('job-'+i,of[i%of.length]))
  const {snapshot:s}=await boot(page,s=>{s.queue.jobs=jobs(11)})
  const next=async(all:Job[])=>{s.queue.jobs=all;await page.getByRole('button',{name:'Refresh usage and probes'}).click()}
  await expect(beads(page)).toHaveCount(11)
  // No two of them cover each other.
  const boxes=await beads(page).evaluateAll(all=>all.map(b=>b.getBoundingClientRect()).map(r=>[r.x+r.width/2,r.y+r.height/2,r.width]))
  for(const [i,[x,y,wide]] of boxes.entries())for(const [u,v] of boxes.slice(i+1))expect(Math.hypot(x-u,y-v)).toBeGreaterThan(wide*.8)
  await next(jobs(13))
  await expect(beads(page)).toHaveText(['5','4','4'])
  await expect(beads(page).first()).toHaveAccessibleName('Claude: 5 jobs. Show them in Live')
  // A few less do not split them again at once.
  await next(jobs(8))
  await expect(beads(page)).toHaveText(['3','3','2'])
  await next(jobs(7))
  await expect(beads(page)).toHaveCount(7)
  // A number of any length has room beside its mark.
  await next(jobs(24,['claude']))
  await expect(beads(page)).toHaveText(['24'])
  expect(await beads(page).evaluate(b=>{
    const words=document.createRange();words.selectNodeContents(b)
    const {left,right}=words.getBoundingClientRect(),r=b.getBoundingClientRect();return Math.min(left-r.left,r.right-right)
  })).toBeGreaterThanOrEqual(4)
  // Where even the marks are too many, the last bead counts the rest.
  const many=Array.from({length:14},(_,i)=>'server-'+i)
  for(const id of many)s.workers[id]=agent(id)
  await next(jobs(14,many))
  await expect(beads(page)).toHaveCount(11)
  // It grows where it is under the pointer, and does not leave its place.
  await page.emulateMedia({reducedMotion:'no-preference'})
  await home(page).hover()
  const rest=page.getByRole('button',{name:'+4',exact:true}),middle=()=>rest.evaluate(b=>{const r=b.getBoundingClientRect();return r.x+r.width/2})
  const was=await middle()
  await rest.hover()
  await expect(rest).toHaveCSS('scale','1.1')
  expect(Math.abs(await middle()-was)).toBeLessThan(3)
  await page.emulateMedia({reducedMotion:'reduce'})
  await expect(rest).toHaveCSS('scale','none')
  await rest.click()
  await expect(page.getByRole('heading',{name:'Live',exact:true,level:1})).toBeVisible()
})

test('the headline says what goes on, and gives its place to what needs a person',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  expect([headline(0,2),headline(9,12),headline(9,0)]).toEqual(['No agents yet','12 at work','All at rest'])
  const {snapshot:s}=await boot(page), title=page.getByRole('heading',{level:1})
  await expect(title).toHaveText('3 work entries')
  // One agent has two of the three jobs.
  await expect(page.getByText('4 agents on 1 computer. 2 working on 3 jobs, 2 ready.')).toBeVisible()
  await expect(page.getByText('Nothing needs you.')).toBeVisible()
  s.inbox={done:[],always:[],entries:[{id:'held-odd-check',kind:'held',job:'odd-check',ask:'Try this job again?',why:'The check itself broke.',waiting:1,
    answers:[{id:'retry',label:'Try again',away:true}]}]}
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(title).toHaveText('Try this job again?')
  await expect(page.getByText('Nothing needs you.')).toHaveCount(0)
})

test('a wait for an update is waiting, and not something for a person',async({page})=>{
  const {snapshot:s}=await boot(page)
  s.queue.hold={reason:'update',until:s.as_of+90}
  const later={...job('later','claude',false),status:'queued'}
  delete later.calling
  s.queue.jobs=[later]
  s.queue.counts={queued:1,running:0}
  expect(nextStatus(s)).toBe('Updating')
  expect(jobSays(s,s.queue.jobs[0])).toContain('after the update')
  expect(waits.includes(s.queue.jobs[0].status)).toBe(true)
  expect(toReview(s,s.queue.jobs[0])).toBe(false)
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await visit(page,'queue')
  await expect(page.getByText(/New jobs wait while a program is updated/)).toBeVisible()
})

test('a job of the loop reads as its kind and its area, and its ID stays in reach',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  const id='improve-main-results-recovery-1944'
  expect([jobName(id),jobNumber(id),jobTitle(id)]).toEqual(['Improve results recovery','1944','Improve results recovery 1944'])
  expect(jobTitle('judge-main-newcomer-1952')).toBe('Judge newcomer 1952')
  // A loop with a name of its own keeps it, and so does every other job.
  expect(jobTitle('judge-night-parser-7')).toBe('Judge night parser 7')
  for(const other of ['first','improve','improve-the-parser','judge-7','fix-improve-main-parser-7'])expect(jobTitle(other)).toBe(other)
  // The change of a job is made again under its own ID.
  expect(revisionId(id,[])).toBe(id+'-r2')
  expect(jobTitle(id+'-r2')).toBe('Improve results recovery 1944-r2')
  const long='rename-the-settings-of-the-notification-service-in-every-package-7'
  await page.setViewportSize({width:800,height:700})
  await boot(page,s=>{s.queue.jobs=[job(id,'claude'),{...job('judge-main-work-1950','grok',false),status:'verified'},{...job(long,'grok',false),status:'verified'}]})
  await expect(beads(page)).toHaveAccessibleName('Claude, Improve results recovery. Show its steps')
  await expect(beads(page)).toHaveAttribute('title','Claude, Improve results recovery\n'+id)
  await expect(page.getByRole('region',{name:'Working now'}).getByTitle(id)).toContainText('Improve results recovery 1944')
  const results=page.getByRole('table',{name:'Recent work'})
  await expect(results.getByTitle('judge-main-work-1950')).toHaveText('Judge work 1950')
  // A name that is too long gives way in the middle, as those of a series differ at the end.
  const name=results.getByTitle(long).locator('.jobName')
  await expect(name).toHaveText(long)
  expect(await name.evaluate(el=>{const [front]=el.children as unknown as HTMLElement[],end=document.createRange();end.selectNodeContents(el.lastChild!)
    return [front.scrollWidth>front.clientWidth,end.getBoundingClientRect().right<=el.closest('td')!.getBoundingClientRect().right]})).toEqual([true,true])
  await results.getByTitle('judge-main-work-1950').click()
  await expect(page.getByRole('dialog',{name:'Judge work 1950'})).toBeVisible()
})

test('only a worker goes by its model, and a tool or a member of the team by its own name',async({page})=>{
  await demo(page)
  // This factory has a worker called codex, and one called devin.
  const main=page.locator('main'),models=/GPT|SWE|Gemini 4|GLM 5|Grok 4/
  await visit(page,'Connections')
  await expect(page.getByRole('button',{name:'Devin and Grok'})).toBeVisible()
  for(const view of ['Network','Shared memory']){
    await visit(page,view)
    if(view==='Shared memory')await main.getByRole('button',{name:/^Members/}).click()
    await expect(main).toContainText('Devin')
    await expect(main).not.toContainText(models)
  }
})

test('recent work is what came out, the latest first and a line each',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  const row=(id:string,status:string,ago:number):Job=>({...job(id,'grok',false),status,updated_at:now-ago*60})
  await boot(page,s=>{s.queue.jobs=[job('at-work','claude'),row('waits','queued',0),row('stuck','held',0),row('given-up','cancelled',0),row('parser','verified',9),row('lexer','failed',3),
    row('left','abandoned',12),row('done-before','already_passing',30),...[40,50,60].map(ago=>row('old-'+ago,'verified',ago))]})
  const results=page.getByRole('table',{name:'Recent work'}).getByRole('row')
  await expect(results).toHaveText(['lexerFailedGrok3m ago','parserVerifiedGrok9m ago','leftAbandonedGrok12m ago','done-beforeAlready passingGrok30m ago','old-40VerifiedGrok40m ago','old-50VerifiedGrok50m ago'])
  expect(new Set(await results.evaluateAll(all=>all.map(r=>Math.round(r.getBoundingClientRect().height)))).size).toBe(1)
})

test('jobs that wait for the same are one line, and the next one stands first below it',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  const why=(time:string)=>`Waits for claude, which is busy but should deliver in about ${time}, sooner than grok, which has room: 4 of 5 such jobs succeeded at about 9 min each.`
  const row=(id:string,added:number,more:Partial<Job>={}):Job=>({...job(id,'grok',false),status:'queued',writer:null,units:0,submitted_ns:(now-added*60)*1e9,...more})
  const {snapshot:s}=await boot(page,s=>{s.queue.counts={running:1,queued:6,held:1,verified:1};s.queue.jobs=[job('at-work','claude'),row('second',30,{why:why('3 min')}),row('third',5,{why:why('90 s')}),
    row('first',1,{priority:9,why:why('4 min')}),row('any',7,{why:'Everyone who may do it is busy.'}),row('fresh',2),row('no-room',9,{status:'paused',reason:'waiting_for_capacity'}),
    row('stuck',9,{status:'held',writer:'grok',units:2}),row('over',50,{status:'verified',writer:'grok',units:1})]})
  const lines=page.locator('.markLine'),says=['3 wait for Claude, and the first should be done in about 90 s','1 waits for room on an account','1 waits for an agent with room','1 waits in line']
  await expect(page.getByRole('region',{name:'Waiting',exact:true}).locator(lines)).toHaveText(says)
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:/^Work/}).click()
  await expect(page.locator('.lead')).toHaveText('1 at work, 6 wait')
  await expect(lines).toHaveText(says)
  // What needs a person is on top, and what is over comes last.
  await expect(page.locator('main h2')).toHaveText(['Needs your review','Working now','Waiting','Last 24 hours','Done'])
  const rows=page.getByRole('table',{name:'Waiting for Claude'}).getByRole('row')
  // Nobody works on them and nothing was spent, so neither is said.
  await expect(rows).toHaveText(['first1m ago','second30m ago','third5m ago'])
  await expect(rows.first()).toHaveAttribute('title',why('4 min').replace('claude','Claude').replace('grok','Grok'))
  const high=await page.locator('table.jobs[aria-label^=Waiting] tr').evaluateAll(all=>all.map(r=>Math.round(r.getBoundingClientRect().height)))
  expect(new Set(high).size).toBe(1)
  // Nobody is waited for once the queue has stopped.
  s.queue.consumer_active=false
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(lines).toHaveText(['5 wait until the queue runs','1 waits for room on an account'])
  // A long line of them shows the next few, and the rest on request.
  s.queue.jobs=Array.from({length:12},(_,i)=>row('job-'+i,60-i))
  await visit(page,'Changes')
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await visit(page,'Queue')
  await expect(page.locator('table.jobs tr')).toHaveCount(5)
  await page.getByRole('button',{name:'Show 7 more'}).click()
  await expect(page.locator('table.jobs tr')).toHaveCount(12)
})

test('Home asks little while agents work, and draws only what changed',async({page})=>{
  await page.clock.install()
  const drawn=await countDates(page)
  const {snapshot:s,times}=await boot(page,s=>{s.queue.jobs.push({...job('parser','grok',false),status:'verified'})})
  await expect(page.getByRole('table',{name:'Recent work'})).toContainText('parser')
  const [once,asked]=[await drawn(),times('snapshot')]
  // It is asked for eight times. Only the words for how long ago change, every ten seconds.
  for(let i=1;i<=8;i++){
    await page.clock.runFor(3600)
    await expect.poll(()=>times('snapshot')).toBe(asked+i)
  }
  expect(await drawn()).toBeLessThanOrEqual(4*once)
  // The jobs say who works, so the record of all calls is read once and then rarely.
  expect(times('activity')).toBeLessThanOrEqual(3)
  s.queue.jobs[3].status='failed'
  await page.clock.runFor(3600)
  await expect(page.getByRole('table',{name:'Recent work'})).toContainText('Failed')
  // Thousands of jobs do not make it rarer. Only with very many the engine gets more time between two readings.
  const next=async()=>{const many=times('snapshot');await page.clock.runFor(3600);await expect.poll(()=>times('snapshot')).toBe(many+1)}
  s.queue.all_counts={verified:3000}
  await next();await next()
  s.queue.all_counts={verified:20_000}
  await next()
  const many=times('snapshot')
  await page.clock.runFor(4000)
  expect(times('snapshot')).toBe(many)
  await page.clock.runFor(2000)
  await expect.poll(()=>times('snapshot')).toBe(many+1)
})

test('a dialog, the leader and the theme do not draw the page again',async({page})=>{
  await page.clock.install()
  const drawn=await countDates(page)
  await boot(page)
  const place=(name:string)=>page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name,exact:true}).click()
  await place('Work')
  await expect(page.locator('table.jobs')).toContainText('first')
  // Nothing ticks from here on.
  await page.clock.pauseAt(Date.now()+60_000)
  const once=await drawn()
  expect(once).toBeGreaterThan(0)
  await page.getByRole('button',{name:'Search and commands'}).click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.keyboard.press('Escape')
  await page.locator('table.jobs').getByText('first').click()
  await expect(page.getByRole('dialog',{name:'first'})).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await page.getByRole('button',{name:/^(Hide|Show) leader/}).click()
  await page.getByRole('button',{name:/^(Hide|Show) leader/}).click()
  await page.getByRole('button',{name:'Switch theme'}).click()
  await expect(page.locator('html')).toHaveAttribute('data-shade','dim')
  expect(await drawn()).toBe(once)
  await place('Home');await place('Work')
  expect(await drawn()).toBeGreaterThan(once)
})

test('the last state is there at once, while the engine still starts',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  const {snapshot:s,asked,times}=await boot(page,s=>{s.queue.jobs[1].status='verified'})
  // Little shows the public cases, so nobody asks for them here.
  expect(times('catalog')).toBe(0)
  const work=page.getByRole('table',{name:'Recent work'}), kept=()=>page.evaluate(()=>localStorage.getItem('spool.last'))
  await expect(work).toContainText('second')
  await expect.poll(kept).toContain('second')
  // From here on the engine starts only when it is told to.
  let start=()=>{}, begun:string[]=[]
  await page.exposeFunction('engineStarts',(op:string)=>{begun.push(op);return new Promise<void>(done=>{const last=start;start=()=>{last();done()}})})
  await page.addInitScript(()=>{
    const w=window as unknown as {engineStarts:(op:string)=>Promise<void>;__TAURI_INTERNALS__:{invoke:(name:string,frame:{request:Operation})=>Promise<unknown>}},shell=w.__TAURI_INTERNALS__,ask=shell.invoke
    let first=true
    shell.invoke=async(name,frame)=>{if(first||frame.request.op==='bootstrap'){first=false;await w.engineStarts(frame.request.op)}return ask(name,frame)}
  })
  s.queue.jobs[1].id='another'
  const before=asked.length
  await page.reload()
  await expect(work).toContainText('second')
  // Whatever else the page wants waits until the factory is open.
  await page.waitForTimeout(300)
  expect([begun,asked.length]).toEqual([['bootstrap'],before])
  start()
  await expect(work).toContainText('another')
  await expect(work).not.toContainText('second')
  // How old it is shows only when that matters.
  await expect(page.getByText(/, read .* ago/)).toHaveCount(0)
  begun=[]
  await page.evaluate(()=>{const last=JSON.parse(localStorage.getItem('spool.last')!);last.snapshot.as_of-=780;localStorage.setItem('spool.last',JSON.stringify(last))})
  await page.reload()
  await expect(page.getByText(', read 13m ago')).toBeVisible()
  start()
  await expect(page.getByText(', read 13m ago')).toHaveCount(0)
  // The state of another version is not looked at.
  await page.evaluate(()=>localStorage.setItem('spool.last',localStorage.getItem('spool.last')!.replace(/"of":"[^"]*"/,'"of":"another version"').replaceAll('another','stale')))
  begun=[]
  await page.reload()
  await expect.poll(()=>begun).toEqual(['bootstrap'])
  await expect(page.getByText('stale')).toHaveCount(0)
  await expect(work).toHaveCount(0)
  start()
  await expect(work).toContainText('another')
})

test('only jobs that changed come again, and all of them when some are missing',async({page})=>{
  await page.clock.install()
  const old={...job('old','grok',false),status:'verified',updated_at:now-7200}
  const {snapshot:s,asked,times}=await boot(page,s=>{s.queue.jobs.push(old);s.queue.all_counts={running:3,verified:1}})
  const work=page.getByRole('table',{name:'Recent work'}), since=()=>asked.flatMap(r=>r.op==='snapshot'?[r.since]:[]).at(-1)
  const next=async()=>{const before=times('snapshot');await page.clock.runFor(3600);await expect.poll(()=>times('snapshot')).toBe(before+1)}
  await expect(work).toContainText('old')
  expect(since()).toBe(0)
  // It ended just now for the page, which can be minutes after this file was read.
  Object.assign(s.queue.jobs[1],{status:'failed',updated_at:s.as_of})
  s.queue.all_counts={running:2,failed:1,verified:1}
  await next()
  expect(since()).toBe(s.as_of-60)
  await expect(work).toContainText('Failed')
  // At once, as the next reading would bring back what this one had lost.
  expect(await work.innerText()).toContain('old')
  // One more ended long ago, which no answer has brought.
  s.queue.jobs.push({...old,id:'forgotten'});s.queue.all_counts.verified=2
  await next()
  await expect(work).not.toContainText('forgotten')
  await next()
  expect(since()).toBe(0)
  await expect(work).toContainText('forgotten')
  // Of very many the engine leaves out the oldest and says so.
  s.queue.older=4000;s.queue.all_counts.verified=4002
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Work',exact:true}).click()
  await expect(page.getByText('4,000 older jobs are not in this list.')).toHaveCount(0)
  await next()
  await next()
  await expect(page.getByText('4,000 older jobs are not in this list.')).toBeVisible()
  await next()
  expect(since()).toBe(s.as_of-60)
  // The next look comes as soon with forty thousand jobs. It had waited ten seconds.
  s.queue.older=40_000;s.queue.all_counts.verified=40_002
  await next()
  await next()
  await expect(page.getByText('40,000 older jobs are not in this list.')).toBeVisible()
  await next()
  expect(since()).toBe(s.as_of-60)
})

test('a judge that gave no answer that could be used stays in the list and among the results',async({page})=>{
  await page.clock.install()
  const {snapshot:s,asked,times}=await boot(page,s=>{
    s.queue.jobs.push({...job('judge','grok',false),status:'unanswered',updated_at:now-7200});s.queue.all_counts={running:3,unanswered:1}
  })
  const work=page.getByRole('table',{name:'Recent work'})
  for(let n=0;n<3;n++){
    await expect(work.getByRole('row',{name:/judge/})).toContainText('Unanswered')
    const before=times('snapshot')
    await page.clock.runFor(3600)
    await expect.poll(()=>times('snapshot')).toBe(before+1)
  }
  expect(asked.flatMap(r=>r.op==='snapshot'?[r.since]:[])).toEqual([0,...Array(3).fill(s.as_of-60)])
})

test('the app is drawn with the letters it brings, and figures stand in columns',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  await boot(page)
  const drawn=await page.evaluate(async()=>{
    await document.fonts.ready
    const width=(font:string,text:string)=>{const c=document.createElement('canvas').getContext('2d')!;c.font=font;return c.measureText(text).width}
    const own=[document.querySelector('h1,.lead')!,document.querySelector('.railLink span')!].map(el=>{
      const {fontFamily:all,fontWeight:weight}=getComputedStyle(el),at=(face:string)=>width(`${weight} 100px ${face}`,'Resources and Insights')
      return at(all)!==at(all.split(',').slice(1).filter(name=>!name.includes('Hanken')).join())
    })
    return {own,loaded:[...document.fonts].map(f=>f.family.replaceAll('"','')+' '+f.status).sort(),
      figures:['100px Spool','430 100px "Hanken Grotesk"','650 100px "Hanken Grotesk"'].map(font=>new Set([...'0123456789'].map(n=>Math.round(width(font,n)))).size)}
  })
  expect(drawn).toEqual({own:[true,true],loaded:['Hanken Grotesk loaded','Spool loaded'],figures:[1,1,1]})
  const face=(name:string)=>page.getByRole('heading',{name,exact:true}).last().evaluate(el=>getComputedStyle(el).fontFamily.split(',')[0].replaceAll('"',''))
  expect(await face('3 work entries')).toBe('Spool')
  expect(await face('Recent work')).toBe('Hanken Grotesk')
  // Where the app speaks it has its letters. The name of a thing stays as its owner wrote it.
  await page.getByRole('button',{name:'New job'}).first().click()
  expect(await face('New job')).toBe('Spool')
  await page.keyboard.press('Escape')
  await beside(page).and(page.getByLabel(/^Codex/)).click()
  expect(await face('Codex')).toBe('Hanken Grotesk')
})

test('a number shows which way it changed, and a press gives way',async({page})=>{
  await page.clock.setFixedTime(now*1000)
  const {snapshot:s}=await boot(page)
  await page.emulateMedia({reducedMotion:'no-preference'})
  const work=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Work',exact:true})
  const next=async(n:number)=>{s.queue.counts.queued=n;await page.getByRole('button',{name:'Refresh usage and probes'}).click();await expect(work.locator('.badge')).toHaveText(n+' waiting')}
  await next(3)
  // It was not there before, so it only appears.
  await expect(work.locator('.count')).toHaveClass('count')
  await next(5)
  await expect(work.locator('.count')).toHaveClass('count up')
  await next(4)
  await expect(work.locator('.count')).toHaveClass('count down')
  // One more at work: the headline says so, and a bead grows into its place.
  const [most]=s.queue.jobs,beads=page.locator('.bead'),n=await beads.count()
  s.queue.jobs=[...s.queue.jobs,{...most,id:'one-more',run:'q-one-more',writer:'grok',calling:{...most.calling!,workers:['grok']}}]
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(page.getByRole('heading',{level:1}).locator('.count')).toHaveClass('count up')
  await expect(page.getByRole('heading',{level:1})).toHaveText('4 work entries')
  await expect(beads).toHaveCount(n+1)
  await expect(beads.last()).toHaveCSS('animation-name','beadIn')
  const button=page.getByRole('button',{name:'New job'}).first()
  await button.hover();await page.mouse.down()
  await expect(button).toHaveCSS('scale','0.94')
  await page.mouse.up()
})

test('rows slide to a new place and a new one arrives, but not for whoever asked for less motion',async({page})=>{
  const done=(id:string,ago:number)=>({...job(id,'grok',false),status:'verified',updated_at:now-ago*60})
  const {snapshot:s}=await boot(page,s=>{s.queue.jobs=[done('old',9),done('older',12)]})
  // What moved, and from where: the row of a job, or a panel by its name.
  await page.evaluate(()=>{
    const moved:string[][]=[],animate=Element.prototype.animate
    Object.assign(window,{moved})
    Element.prototype.animate=function(frames,time){
      if(this.matches('tr,li'))moved.push([this.querySelector('.jobName,span')!.textContent!,(frames as Keyframe[])[0].opacity===0?'new':String((frames as Keyframe[])[0].translate)])
      return animate.call(this,frames,time)}
  })
  const moved=()=>page.evaluate(()=>(window as unknown as {moved:string[][]}).moved.splice(0))
  const rows=page.getByRole('table',{name:'Recent work'}).getByRole('row')
  const add=async(id:string,ago:number)=>{
    s.queue.jobs=[...s.queue.jobs,done(id,ago)]
    await page.getByRole('button',{name:'Refresh usage and probes'}).click()
    await expect(rows.first()).toContainText(id)
  }
  await expect(rows).toHaveCount(2)
  await add('first',5)
  expect(await moved()).toEqual([])
  await page.emulateMedia({reducedMotion:'no-preference'})
  await add('second',1)
  const [fresh,...others]=await moved()
  expect(fresh).toEqual(['second','new'])
  expect(others.map(([id,from])=>[id,/^0px -\d/.test(from)])).toEqual([['first',true],['old',true],['older',true]])
  // The same for what a person puts into another order.
  await page.getByRole('button',{name:'Customize'}).click()
  await moved()
  await page.getByRole('button',{name:'Move Live down'}).click()
  const [first,second,...more]=await moved()
  expect([first[0],second[0],more]).toEqual(['Work','Live',[]])
  expect([parseFloat(first[1].split(' ')[1])>0,parseFloat(second[1].split(' ')[1])<0]).toEqual([true,true])
})

test('the text has four sizes, which the window draws, the settings offer and the keys change',async({page})=>{
  const {asked}=await boot(page),sizes=()=>asked.flatMap(r=>r.op==='textSize'?[r.percent]:[])
  await page.keyboard.press('ControlOrMeta+,')
  const size=page.getByRole('dialog').getByRole('group',{name:'Text size'})
  await expect(size.getByRole('button',{name:'Normal',exact:true})).toHaveAttribute('aria-pressed','true')
  // The window has that size when it opens.
  expect(sizes()).toEqual([])
  await size.getByRole('button',{name:'Large',exact:true}).click()
  await expect.poll(sizes).toEqual([115])
  await page.keyboard.press('Escape')
  // It ends at the last one.
  for(const key of ['=','=','-'])await page.keyboard.press('ControlOrMeta+'+key)
  await expect.poll(sizes).toEqual([115,135,115])
  await page.keyboard.press('ControlOrMeta+=')
  await page.keyboard.press('ControlOrMeta+,')
  await expect(size.getByRole('button',{name:'Very large'})).toHaveAttribute('aria-pressed','true')
  // It is asked for again as soon as the app opens.
  asked.length=0
  await page.reload()
  await expect.poll(sizes).toEqual([135])
})

test('the place you are in opens into the page',async({page})=>{
  await boot(page)
  const off=()=>page.locator('.navList').evaluate(list=>{
    const plate=getComputedStyle(list,'::after'),here=list.querySelector('[aria-current] svg')!.getBoundingClientRect(),box=list.getBoundingClientRect(),page=document.querySelector('.workbench')!.getBoundingClientRect()
    return Math.max(Math.abs(box.top+parseFloat(plate.top)+new DOMMatrix(plate.transform).m42+parseFloat(plate.height)/2-here.top-here.height/2),
      Math.abs(box.right-page.left),plate.backgroundColor===getComputedStyle(document.body).backgroundColor?0:99)
  })
  for(const density of ['roomy','compact']){
    await page.locator('html').evaluate((el,density)=>{el.dataset.density=density},density)
    for(const place of ['Work','Insights','Home']){
      await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:place,exact:true}).click()
      expect(await off(),place+', '+density).toBeLessThan(1)
    }
  }
  // This page is in none of the places.
  await visit(page,'Contribute')
  expect(await page.locator('.navList').evaluate(list=>getComputedStyle(list,'::after').opacity)).toBe('0')
})

test('every text reaches 4.5 to 1 in all shades and accents',async({page})=>{
  await boot(page)
  const weak=await page.evaluate(()=>{
    const root=document.documentElement,probe=document.body.appendChild(document.createElement('i')),low:string[]=[]
    const light=(name:string)=>{
      probe.style.color=name.startsWith('#')?name:'var(--'+name+')'
      const [r,g,b]=getComputedStyle(probe).color.match(/\d+/g)!.map(v=>Number(v)/255).map(v=>v<=.03928?v/12.92:((v+.055)/1.055)**2.4)
      return .2126*r+.7152*g+.0722*b
    }
    const sheets=['paper','bg','float','hover']
    const pairs=[...['ink','text','soft','quiet','brand','good','warn','bad','teal'].flatMap(text=>sheets.map(sheet=>[text,sheet])),
      ['brand','haze'],['brand','tint'],['ink','tint'],['good','ok-bg'],['warn','warn-bg'],['bad','bad-bg'],['#fff','solid'],['#fff','solid-hover']]
    for(const [theme,shade] of [['light',''],['dark',''],['dark','dim']])for(const accent of ['indigo','woad','verdigris','cochineal','walnut','graphite']){
      Object.assign(root.dataset,{theme,shade,accent})
      for(const [text,sheet] of pairs){
        const [a,b]=[light(text),light(sheet)].sort((x,y)=>y-x),ratio=(a+.05)/(b+.05)
        if(ratio<4.5)low.push([accent,shade||theme,text,'on',sheet,ratio.toFixed(2)].join(' '))
      }
    }
    return [...new Set(low)]
  })
  expect(weak).toEqual([])
})

test('cloud details distinguish the requested model and mode from owner observations',async({page})=>{
  await page.clock.install({time:now*1000})
  await page.setViewportSize({width:420,height:930})
  const base={id:'codex:'+'c'.repeat(64),tool:'Codex',mark:'codex',source:'owner_local',working:true,observed_at:now-1,until:now+119}
  const row={...base,observers:['1'.repeat(64),'2'.repeat(64)],requested_model:'gpt-6.2-sol',requested_mode:'standard',observed_model:'gpt-6.3-astra',observed_mode:'persistent'}
  const displayed=reportedCloudWorking([row,row],now)
  expect(displayed).toHaveLength(1)
  expect(displayed[0]).toMatchObject({requested_model:'gpt-6.2-sol',observed_model:'gpt-6.3-astra',observed_mode:'persistent'})
  expect(reportedCloudWorking([{...base,requested_model:'gpt-6.3-astra'}],now)[0]).not.toHaveProperty('observed_model')
  expect(reportedCloudWorking([row,{...row,observed_model:'gpt-6.2-sol'},row],now)[0]).not.toHaveProperty('observed_model')
  expect(reportedCloudWorking([{...row,observed_model:'https://example.invalid/private'}],now)[0]).not.toHaveProperty('observed_model')
  for(const observers of [[],['private'],['b'.repeat(64),'b'.repeat(64)],null]){
    expect(reportedCloudWorking([{...row,observers}],now)).toEqual([])
  }
  expect(reportedCloudWorking([row,{...row,working:false}],now)).toEqual([])
  expect(reportedCloudWorking([row],now+119)).toEqual([])
  await boot(page,s=>{s.queue.jobs=[];s.queue.counts={}},'light',[],{on:true,reported_cloud:[row]})
  const badge=page.locator('.bead.cloudActivity')
  await expect(badge).toHaveCount(1)
  await expect(badge).toHaveAccessibleName(/provider session unverified.*Requested GPT-6.2 Sol.*standard.*Owner observed GPT-6.3 Astra.*persistent/i)
  const reports=page.getByRole('region',{name:'Working now'})
  await expect(reports).toContainText('Owner observed GPT-6.3 Astra')
  await expect(reports).not.toContainText(row.observers[0])
  await expect(page.getByRole('heading',{name:'Reported cloud activity'})).toBeVisible()
  await expect.poll(()=>page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true)
})
