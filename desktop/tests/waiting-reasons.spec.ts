import {expect,test,visit} from './app'
import {calm,demo} from './demo'
import {jobSays,staleQueue,waiting} from '../src/model'
import type {Job,Snapshot} from '../src/types'

const s=calm.snapshot,now=s.as_of
const heading='Input too large on every considered route',split='Split into smaller jobs with the same checks.'
const part=(bytes:number,limit=196608,role='writer')=>role+' minimum request '+bytes+' bytes, largest rejected limit '+limit+' bytes'
const note=(...parts:string[])=>heading+': '+parts.join('; ')+'. '+split
const full=(line:string)=>'Nobody can take this job now.\n'+line+'\n  private-worker: private details'
const job=(id:string,why:string|null,extra:Partial<Job>={}):Job=>({...s.queue.jobs[0],id,run:'q-'+id,status:'blocked',writer:null,calling:undefined,
  binding:null,units:0,reason:'no_eligible_route',why,updated_at:now-20,submitted_ns:(now-120)*1e9,...extra})
function reading(jobs:Job[],as_of=now):Snapshot{
  const counts:Record<string,number>={}
  for(const j of jobs)counts[j.status]=(counts[j.status]??0)+1
  const eligible_actions=Object.fromEntries(Object.keys(s.actions).slice(0,6).map(id=>[id,s.eligible_actions.opus]))
  return {...s,as_of,live:false,eligible_actions,queue:{...s.queue,counts,all_counts:counts,away:[],jobs}}
}

test('only the fixed size receipt explains an input block',()=>{
  const writer=part(201,200),reader=part(301,300,'reader'),valid=note(reader,writer)
  for(const why of [valid,full(valid),full(valid).replaceAll('\n','\r\n')]){
    const says=jobSays(s,job('both',why))
    expect(says).toContain('Reader minimum request 301 bytes')
    expect(says).toContain('Writer minimum request 201 bytes')
    expect(says).toContain(split)
    expect(says).not.toContain('private')
  }
  const unknown=[null,'',note(writer,writer),note(part(200,200)),note(part(12,0)),note(part(12,1,'worker')),
    note(part(Number.MAX_SAFE_INTEGER+1)),full('  detail: '+valid),valid+' extra',full(valid.replace(split,'Do something else.')),
    'Nobody can take this job now.\n  private-worker: no free slots']
  for(const why of unknown){
    const says=jobSays(s,job('unknown',why))
    expect(says).toContain('No route qualified')
    expect(says).not.toMatch(/private|Split|too large|Do something else/)
  }
  const tasks=[job('large',valid),job('larger',full(note(part(401,200)))),job('other',null),job('disk',valid,{reason:'disk_full'}),
    job('sign-in',valid,{reason:'signed_out'}),job('pinned',valid,{pool_sha256:'other',plan:'old'}),job('held',valid,{status:'held'})]
  expect(waiting(s,tasks).map(w=>w.jobs.map(j=>j.id))).toEqual([['large','larger'],['other'],['disk'],['sign-in']])
  for(const j of tasks.slice(2))expect(jobSays(s,j)).not.toContain(split)
  for(const extra of [{status:'queued'},{cancels:true},{reason:'no_agent_allowed'}])
    expect(jobSays(s,job('other',full(valid),extra))).not.toMatch(/private|Split|too large/)
  const at=Math.floor(Date.now()/1000)
  for(const time of [0,NaN,at+60,at-30])expect(staleQueue(reading([],time),'')).toBe(true)
  expect(staleQueue(reading([],at),'failed')).toBe(true)
  expect(staleQueue(reading([],at),'')).toBe(false)
})

// As `spool status --jobs` gives them for one request of 567,213 bytes, with two files and a budget of 2 and of 1.
const large=full(note(part(567213,393216))),divided=large+'\nSplit into 2 smaller jobs with the same checks.',
  unpaid=large+'\nIts budget of 1 does not pay for 2 smaller jobs.'

test('a job that Spool has split waits for its parts and asks nobody to split it',()=>{
  for(const [why,into] of [[divided,'2 smaller jobs'],[divided.replaceAll('\n','\r\n'),'2 smaller jobs'],[split,'smaller jobs']]){
    const whole=job('whole',why)
    expect(jobSays(s,whole)).toBe('It was too large for every considered route, so Spool split it into '+into+'. It passes once its own checks pass on their changes together.')
    expect(waiting(s,[whole])).toEqual([{says:'for smaller jobs to pass',jobs:[whole]}])
  }
  // Only the last line says what became of it. What follows a split means that it is stuck again.
  for(const why of [divided+'\nThey are done, but a part has become too large.',large+'\n  private-worker: Split into 2 smaller jobs with the same checks.',
    large+'\nSplit into 0 smaller jobs with the same checks.',divided+' private']){
    expect(jobSays(s,job('whole',why))).toContain('Writer minimum request 567,213 bytes, largest rejected limit 393,216 bytes. '+split)
    expect(waiting(s,[job('whole',why)])[0].says).toBe('because the input is too large')
  }
  expect(jobSays(s,job('whole',divided,{status:'failed',reason:'split_failed'}))).not.toContain('Spool split it')
  // After an edit of the pool file it still waits for them, and only one that was not split needs a new look at its routes.
  const edited=job('whole',divided,{pool_sha256:'other'})
  expect(waiting(s,[edited])).toEqual([{says:'for smaller jobs to pass',jobs:[edited]}])
  expect(waiting(s,[job('whole',large,{pool_sha256:'other'})])[0].says).toBe('for a route check in this pool')
})

test('a job whose budget is too small to split it says so',()=>{
  expect(jobSays(s,job('whole',unpaid))).toMatch(/393,216 bytes\. Split into smaller jobs with the same checks\. Its budget of 1 does not pay for 2 smaller jobs\.$/)
  for(const why of [large+'\n  private-worker: Its budget of 1 does not pay for 2 smaller jobs.',unpaid+' private'])
    expect(jobSays(s,job('whole',why))).not.toMatch(/budget|private/)
})

test('Home warns of a job that is too large and not of one whose parts are at work',async({page})=>{
  const snapshot=reading([job('whole',divided),job('whole-s1',null,{status:'running',writer:'opus',reason:null}),job('whole-s2',null,{status:'queued',reason:null})])
  await demo(page,{snapshot})
  const region=page.getByRole('region',{name:'Waiting',exact:true})
  await expect(region).toContainText('1 waits for smaller jobs to pass')
  await expect(region).not.toContainText(/too large|567,213|Split into|private/)
  await region.getByRole('button',{name:'Show 1 job waiting for smaller jobs to pass'}).click()
  await region.getByRole('button',{name:'whole',exact:true}).click()
  const sheet=page.getByRole('dialog')
  await expect(sheet).toContainText('Spool split it into 2 smaller jobs.')
  await expect(sheet).not.toContainText(/Input too large|private/)
  snapshot.queue.jobs=[job('whole',unpaid)]
  await sheet.getByRole('button',{name:'Refresh job status'}).click()
  await expect(sheet).toContainText('Its budget of 1 does not pay for 2 smaller jobs.')
  await expect(sheet).not.toContainText('private')
  await page.keyboard.press('Escape')
  await expect(region).toContainText(heading)
  await expect(region).toContainText('567,213 bytes')
})

test('Home and Work show one reason for ten different jobs and open the exact receipt',async({page})=>{
  const jobs=[196901,197000,200000,203100,214000,215000,216000,256000,265000,280644]
    .map((n,i)=>job('import-'+(i+1),i%2?note(part(n)):full(note(part(n)))))
  const snapshot=reading(jobs)
  await demo(page,{snapshot})
  const waiting=page.getByRole('region',{name:'Waiting',exact:true})
  const group=async()=>{
    await expect(waiting.getByText(heading,{exact:true})).toHaveCount(1)
    await expect(waiting).toContainText('196,901–280,644 bytes')
    await expect(waiting).toContainText('Largest rejected limit')
    await expect(waiting).toContainText('196,608 bytes')
    await expect(waiting.getByText(split,{exact:true})).toBeVisible()
    await expect(waiting).toContainText('6 routes eligible before mission checks')
    await expect(waiting).toContainText('0 jobs running in this queue')
    await expect(waiting).not.toContainText(/private|for an agent that may/)
  }
  await group()
  await expect(page.getByRole('heading',{level:1})).toHaveText('10 jobs waiting')
  await expect(page.getByText('Nothing needs you.')).toHaveCount(0)
  const inspect=waiting.getByRole('button',{name:'Show 10 jobs'})
  await inspect.focus()
  await page.keyboard.press('Enter')
  await expect(waiting.getByRole('row')).toHaveCount(10)
  const last=waiting.getByRole('button',{name:'import-10',exact:true})
  await expect(waiting.getByRole('row').last()).toContainText('Writer 280,644 bytes')
  await last.focus()
  await page.keyboard.press('Enter')
  const sheet=page.getByRole('dialog')
  await expect(sheet).toContainText('Writer minimum request 280,644 bytes')
  await expect(sheet).toContainText(split)
  await expect(sheet).not.toContainText(/196,901|private|No agent may/)
  jobs[9].why=full(note(part(210000)))
  await sheet.getByRole('button',{name:'Refresh job status'}).click()
  await expect(sheet).toContainText('210,000 bytes')
  await expect(sheet).not.toContainText('280,644')
  await page.keyboard.press('Escape')
  await expect(last).toBeFocused()
  jobs[9].why=note(part(280644))
  await waiting.getByRole('button',{name:'Refresh status'}).click()
  await waiting.getByRole('button',{name:'View all in Queue'}).click()
  await group()
  await waiting.getByRole('button',{name:'import-1',exact:true}).click()
  await expect(sheet).toContainText('Writer minimum request 196,901 bytes')
  await expect(sheet).not.toContainText(/280,644|private/)
  // The page reads the queue by itself every few seconds. The button goes with the job, so
  // whoever presses it now can come too late.
  snapshot.queue.jobs=jobs.slice(1)
  await expect(sheet).toContainText('missing from the latest queue receipt')
})

test('mixed receipts keep distinct measurements and unknowns at narrow width',async({page})=>{
  await page.setViewportSize({width:585,height:800})
  const snapshot=reading([job('reader-only',note(part(601,500,'reader'))),
    job('both',full(note(part(401,300,'reader'),part(301,200)))),job('unexplained',full('  private-worker: no free slots')),
    job('space',null,{reason:'disk_full'}),job('login',null,{reason:'signed_out'})],now-60)
  Reflect.deleteProperty(snapshot,'eligible_actions')
  snapshot.queue.unreadable=1
  await demo(page,{snapshot})
  const region=page.getByRole('region',{name:'Waiting',exact:true})
  await expect(region).toContainText('Last reading only. Current status unknown.')
  await expect(region).toContainText('Route eligibility unknown')
  await expect(region).toContainText('1 job receipt could not be read')
  await expect(region).toContainText('0 jobs recorded as running')
  await expect(region).not.toContainText(/0 routes eligible|private/)
  await expect(region).toContainText('Reader minimum request')
  await expect(region).toContainText('401–601 bytes')
  await expect(region).toContainText('300–500 bytes')
  await expect(region).toContainText('Writer minimum request (1 job)')
  await expect(region).toContainText('1 waits because no route qualified')
  await expect(region).toContainText('1 waits for space on a computer')
  await expect(region).toContainText('1 waits for you to sign in')
  await region.getByRole('button',{name:/Show 2 jobs/}).click()
  for(const area of [page.locator('main'),region.locator('.tableWrap')])
    expect(await area.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  await region.getByRole('button',{name:'both',exact:true}).click()
  const sheet=page.getByRole('dialog')
  await expect(sheet).toContainText('Current status unknown')
  await expect(sheet).toContainText('Writer minimum request 301 bytes')
  await expect(sheet).not.toContainText(/601|private/)
  snapshot.as_of=now
  snapshot.eligible_actions={}
  snapshot.queue.unreadable=0
  snapshot.queue.jobs[1].reason='signed_out'
  await sheet.getByRole('button',{name:'Refresh job status'}).click()
  await expect(sheet).toContainText('Sign in to it again')
  await expect(sheet).not.toContainText(/too large|private|Current status unknown/)
  await page.keyboard.press('Escape')
  await expect(region).toContainText('0 routes eligible before mission checks')
  await expect(region).not.toContainText(/Writer minimum request|could not be read/)
})

test('waiting job details still require trust',async({page})=>{
  let described=0
  await demo(page,{snapshot:reading([job('waiting',note(part(201,200)))]),
    bootstrap:{name:'Workshop',file:'pool.json',token:'a'.repeat(64),access:{trusted:false,allIn:false,autoRefresh:false,monitorCompute:false}},
    get describe(){described++;return null}})
  const region=page.getByRole('region',{name:'Waiting',exact:true})
  await region.getByRole('button',{name:/Show 1 job/}).click()
  await region.getByRole('button',{name:'waiting',exact:true}).click()
  await expect(page.getByRole('dialog')).toContainText('Trust this pool')
  expect(described).toBe(0)
})

test('the last reading keeps its queue hold and separates an earlier pool from current work',async({page})=>{
  const current=job('here',full(note(part(201,200))))
  const snapshot=reading([current,job('moved',note(part(900,800)),{pool_sha256:'earlier'}),s.queue.jobs[0]],now-60)
  Reflect.set(snapshot,'eligible_actions',{unknown:{}})
  snapshot.queue.hold={reason:'update',until:now+60}
  await demo(page,{snapshot})
  await page.getByRole('button',{name:'Work',exact:true}).click()
  await expect(page.getByText('Last queue reading',{exact:true})).toBeVisible()
  await expect(page.getByText('New jobs wait while a program is updated')).toBeVisible()
  const region=page.getByRole('region',{name:'Waiting',exact:true})
  await expect(region).toContainText('Route eligibility unknown')
  await expect(region).toContainText('1 job running in this queue')
  await expect(region).toContainText('1 waits for a route check in this pool')
  await expect(region).toContainText('201 bytes')
  await expect(region).not.toContainText('900 bytes')
  await region.getByRole('button',{name:'here',exact:true}).click()
  const sheet=page.getByRole('dialog')
  await expect(sheet).toContainText('Current status unknown')
  snapshot.as_of=now
  delete snapshot.queue.hold
  snapshot.queue.counts=snapshot.queue.all_counts={blocked:1,running:2}
  Object.assign(current,{status:'running',writer:'opus',reason:null})
  await sheet.getByRole('button',{name:'Refresh job status'}).click()
  await expect(sheet).toContainText('Running')
  await expect(sheet).not.toContainText(/Current status unknown|too large|private|Why this agent/)
  await page.keyboard.press('Escape')
  await expect(region).toContainText('2 jobs running in this queue')
  await expect(region).not.toContainText(heading)
  await region.getByRole('button',{name:'moved',exact:true}).click()
  await expect(sheet).toContainText('Job receipt from an earlier pool')
  await expect(sheet).toContainText('900 bytes')
})


for(const {states,summary,unreadable,stale} of [
  {states:['blocked'],summary:'No queued jobs. 1 blocked job.',unreadable:0,stale:false},
  {states:['queued','queued','blocked','paused','held','uncertain','interrupted'],summary:'2 queued jobs. 1 blocked job, 1 paused job, 1 uncertain job, 1 interrupted job, 1 held job.',unreadable:0,stale:false},
  {states:['blocked'],summary:'Recorded: No queued jobs. 1 blocked job.',unreadable:1,stale:false},
  {states:['blocked'],summary:'Last recorded: No queued jobs. 1 blocked job.',unreadable:0,stale:true},
  {states:['queued'],summary:'1 queued job.',unreadable:0,stale:false},
])test('stopped queue distinguishes recorded states: '+summary,async({page})=>{
  const snapshot=reading(states.map((status,i)=>job('fixture-state-'+i,null,{status})),stale?now-60:now)
  Object.assign(snapshot.queue,{consumer_active:false,kept:undefined,paused:false,unreadable})
  await demo(page,{snapshot})
  await visit(page,'Work queue')
  await expect(page.locator('.intro p.lead')).toHaveText('The queue is not running')
  await expect(page.locator('.intro')).toContainText(summary)
  await expect(page.locator('.intro').getByRole('button',{name:'Pause new work'})).toBeVisible()
})

test('a listening queue points to the held job until it leaves Review',async({page})=>{
  const failed=job('failed-check',null,{status:'failed',reason:null})
  const snapshot=reading([job('broken-check',null,{status:'held',reason:'execution_error'}),failed])
  await demo(page,{snapshot})
  await visit(page,'Work queue')
  const lead=page.locator('.intro p.lead')
  await expect(page.getByRole('table',{name:'Needs your review'})).toContainText('Repair it, then try again.')
  await expect(lead).toHaveText('1 job needs your review')
  await expect(page.locator('.intro')).toContainText('Open a job in Review to see what it needs.')
  await page.getByRole('button',{name:/^Failed\s*1$/}).click()
  await expect(page.getByRole('button',{name:'failed-check'})).toBeVisible()
  await expect(lead).toHaveText('1 job needs your review')
  Object.assign(snapshot,reading([failed]))
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(lead).toHaveText('Nothing to do')
})

test('Work counts earlier approvals in the last recorded review even when filtered',async({page})=>{
  await page.setViewportSize({width:585,height:800})
  const snapshot=reading([job('broken-check',null,{status:'held',reason:'execution_error'}),
    job('moved',null,{status:'queued',reason:null,pool_sha256:'earlier',grant_sha256:'c'.repeat(64)})],now-60)
  Object.assign(snapshot.queue,{counts:{held:1},other_pool_pending:1})
  await demo(page,{snapshot})
  await visit(page,'Work queue')
  await page.getByRole('button',{name:/^Review\s*2$/}).click()
  const lead=page.locator('.intro p.lead')
  await expect(lead).toHaveText('Last recorded: 2 jobs need your review')
  await expect(lead).toBeInViewport({ratio:1})
  await page.getByRole('searchbox',{name:'Filter jobs'}).fill('moved')
  await expect(page.getByRole('table',{name:'Needs your review'}).getByRole('row')).toHaveCount(1)
  await expect(lead).toHaveText('Last recorded: 2 jobs need your review')
})

test('a stopped queue with invalid state counts does not report an empty queue',async({page})=>{
  const snapshot=reading([])
  Object.assign(snapshot.queue,{counts:{queued:-1},consumer_active:false,kept:undefined,paused:false})
  await demo(page,{snapshot})
  await visit(page,'Work queue')
  await expect(page.locator('.intro')).toContainText('Queue state counts unknown.')
})
