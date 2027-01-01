import { type Page } from '@playwright/test'
import { expect, soon, test, visit } from './app'
import {join} from 'node:path'
import type { BusReport } from '../src/Bus'
import type { Operation, Snapshot } from '../src/types'

function network(now:number,hash:string):BusReport{
  const rows=[
    ['joined','devin','leader'],['sharing_enabled','operator'],['memory_saved','claude'],
    ['device_reported','devin'],['device_observed','devin'],['queued','operator','claude','one'],
    ['submitted','operator','claude','one'],['delivered','operator','claude','one'],['acknowledged','claude','operator','one'],
    ['submitted','operator','grok','two'],['delivered','operator','devin','three'],['reply_verified','devin','operator','reply'],
  ]
  return {
    version:1,enabled:true,share_all:true,as_of:now,pool_sha256:hash,head:rows.length,oldest:1,
    agents:[
      {id:'operator',role:'human',provider:'spool',channel:'desktop',pending:1},
      {id:'leader',role:'leader',provider:'spool',channel:'leader',pending:0},
      {id:'devin',role:'worker',provider:'devin',channel:'cli',worker:'devin',parent:'leader',pending:2},
      {id:'claude',role:'worker',provider:'claude',channel:'cli',worker:'claude',parent:'leader',pending:0},
      {id:'grok',role:'agent',provider:'grok',channel:'grok-bot',pending:1},
    ],
    events:rows.map(([kind,from,to,id],i)=>({kind,from,to,id,seq:i+1,at:now-(rows.length-1-i)*80})),
    routes:[
      {agent:'devin',transport:'slack',state:'verified',checked_at:now-120},
      {agent:'claude',transport:'duet',state:'stale',checked_at:now-90000},
      {agent:'grok',transport:'grok-bot',state:'configured'},
    ],
    devices:[
      {agent:'devin',kind:'hosted',state:'observed',observed_at:now-8,platform:'linux',cpu_threads:12,
        ram_total_bytes:32*2**30,disk_free_bytes:47*2**30},
      {agent:'devin',kind:'connected',state:'reported',host:'Studio',observed_at:now-80},
      {agent:'claude',kind:'connected',state:'reported',host:'Cedar',observed_at:now-42},
    ],
    deliveries:[
      {id:'one',agent:'claude',transport:'duet',state:'acknowledged',at:now-320},
      {id:'two',agent:'grok',transport:'grok-bot',state:'submitted',at:now-160},
      {id:'three',agent:'devin',transport:'slack',state:'delivered',at:now-80},
    ],
  }
}

async function mailbox(page:Page,mode:'active'|'disabled'|'untrusted'='active',teammates?:Snapshot['teammates']){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:false,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const report=network(now,hash)
  const next={...network(now,hash),events:[{kind:'queued',from:'leader',seq:1,at:now}],
    head:1,routes:[],devices:[],deliveries:[]}
  const other='c'.repeat(64)
  report.enabled=mode==='active'
  const polls:Operation[]=[]
  const reads:Operation[]=[]
  const deviceOps:Extract<Operation,{op:'busDevice'}>[]=[]
  const service:{check?:()=>unknown; record?:()=>unknown; review?:()=>unknown; confirm?:()=>unknown}={}
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  const block:{pending?:Promise<void>}={}
  await page.exposeFunction('networkFixture',async(frame:{token:string;request:Operation})=>{
    const r=frame.request
    const access={trusted:mode!=='untrusted',allIn:false,autoRefresh:false}
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access}
    if(r.op==='factories')return []
    if(r.op==='choose')return {name:'Other',file:'/other/pool.json',token:other,access}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(frame.token!==token&&frame.token!==other)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return frame.token===other?snapshot:{...snapshot,teammates}
    if(r.op==='busDevice'){
      deviceOps.push(r)
      if(!service.record)throw Error('Unexpected computer link')
      return service.record()
    }
    if(r.op==='slackReview'||r.op==='slackConfirm'){
      reads.push(r)
      const action=r.op==='slackReview'?service.review:service.confirm
      if(!action)throw Error('Unexpected Slack review or confirmation')
      return action()
    }
    if(r.op==='slackReplies'){
      reads.push(r)
      if(!service.check)throw Error('Unexpected Slack request')
      return service.check()
    }
    if(r.op==='team')return {version:1,pool_sha256:hash,enabled:true,share_all:true,revision:3,
      agents:report.agents,memories:[],messages:[
        {id:'inbound-local',from:'devin',to:'operator',at:now,reply_to:'three'},
        {id:'inbound-another-root',from:'devin',to:'operator',at:now,reply_to:'three-other'},
        {id:'inbound-another-room',from:'claude',to:'operator',at:now,reply_to:'three'},
        {id:'ordinary',from:'devin',to:'operator',at:now,reply_to:'three'},
        {id:'inbound-sent',from:'operator',to:'devin',at:now,reply_to:'three'},
      ]}
    if(r.op!=='bus'){errors.push(r.op);return null}
    polls.push(r)
    if(frame.token===other)return next
    if(block.pending)await block.pending
    return report
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {networkFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.networkFixture(frame)
    }}})
  })
  await page.goto('/')
  await visit(page,'Network')
  const view=page.getByRole('region',{name:'Agent network'})
  if(mode==='active')await expect(view).toBeVisible()
  const events=view.getByRole('region',{name:'Network events'})
  const directory=view.getByRole('complementary',{name:'Network directory'})
  const button=(name:string)=>view.getByRole('button',{name,exact:true})
  return {report,view,button,events,directory,polls,errors,block,service,reads,deviceOps}
}

test('a focused agent can use both a reported Mac and an observed hosted session, separately from messaging',async({page})=>{
  const {report,view,button,events,directory,polls,errors}=await mailbox(page)
  await events.getByRole('button',{name:'Focus Devin'}).first().click()
  await expect(view.getByLabel('Focus agent',{exact:true})).toHaveValue('devin')
  await expect(view).toContainText('Reports to')
  await expect(view).toContainText('2 pending locally')
  await expect(directory.locator('[data-brand=slack]')).toBeVisible()
  await expect(directory).toContainText('Slack')
  await expect(directory).toContainText('Verified')
  await expect(directory).toContainText('Studio')
  await expect(directory).toContainText('Reported')
  await expect(directory).toContainText('Hosted session on Linux')
  await expect(directory).toContainText('Observed')
  await expect(directory).toContainText('12 threads')
  await expect(directory).toContainText('32 GiB RAM')
  await expect(directory).toContainText('47 GiB free')
  await expect(directory).not.toContainText('Cedar')
  await view.getByLabel('Event kind').selectOption('device_observed')
  await expect(events).toContainText('Device observed')
  await expect(events).not.toContainText('Device reported')
  await button('Clear agent focus').click()
  await expect(directory).toContainText('Cedar')
  report.devices[0].state='stale'
  report.routes[0].transport='dot'
  await button('Refresh network').click()
  await expect(directory).toContainText('OpenAI Dot')
  await expect(directory.getByText('Stale',{exact:true})).toHaveCount(2)
  await view.getByLabel('Event kind').selectOption('delivered')
  await expect(events).toContainText('Slack')
  await expect(events).not.toContainText('OpenAI Dot')
  expect(polls.length).toBeGreaterThanOrEqual(2)
  expect(errors).toEqual([])
})

test('receipt stages retain their exact meaning without reading bodies, IDs or private destinations',async({page})=>{
  await page.setViewportSize({width:790,height:640})
  const {report,view,button,events,errors}=await mailbox(page)
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  await expect(events).toContainText('Queued')
  await expect(events).toContainText('Submitted')
  await expect(events).toContainText('Delivered')
  await expect(events).toContainText('Acknowledged')
  Object.assign(report.events[0],{body:'hidden-raw-body',id:'hidden-memory-id'})
  Object.assign(report.routes[0],{workspace:'hidden-workspace',target:'hidden-destination'})
  Object.assign(report.deliveries[1],{id:'hidden-message-id',agent:'unknown-agent'})
  report.routes[1].transport='hidden-transport'
  report.agents[0].channel='hidden-channel'
  await button('Refresh network').click()
  await expect(view).toContainText('External route')
  await expect(view).not.toContainText('hidden-')
  await button('Deliveries 3').click()
  const receipts=view.getByRole('region',{name:'Delivery receipts'})
  await expect(receipts).toContainText('the service has not confirmed it. Spool does not send it again on its own')
  await expect(receipts).toContainText('The recipient may not have read it')
  await expect(receipts).toContainText('The recipient confirmed that it has the message')
  await expect(receipts).toContainText('Unknown member')
  await expect(view).toContainText('1 awaiting a service receipt')
  await expect(view).not.toContainText('hidden-')
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('Network separates local teammate work from deliveries and hides private words',async({page})=>{
  await page.setViewportSize({width:790,height:680})
  const now=Math.floor(Date.now()/1000)
  const pull={number:42,title:'hidden-title',url:'https://github.com/example/hidden-project/pull/42'}
  const writer={kind:'writer',state:'working' as const,talk:'writer',checked_at:now-20,seen_at:now-60,
    seen:'Answered in Messages',reply:'RESULT hidden-text 👍',asks:'hidden-question',
    open:[pull,{...pull,title:'Updated title'},{...pull,number:91},{...pull,number:17,url:'https://github.com/example/hidden-project/issues/17'}]}
  const {report,view,button,errors,reads}=await mailbox(page,'active',{
    writer,review:{kind:'review',state:'unseen',closed:true,open:[],failed:'hidden-error'},
    other:{kind:'other',state:'idle',talk:'other',seen:'👍',seen_at:now-1,open:[]},
    retired:{kind:'writer',state:'idle',seen:'Answered in Messages',seen_at:now-1,open:[]},
    future:{kind:'writer',state:'idle',talk:'future',seen:'Answered in Messages',seen_at:now+600,open:[]},
  })
  report.deliveries=[]
  await button('Refresh network').click()
  await button('Deliveries 0').click()
  const work=view.getByRole('region',{name:'Teammate work'})
  await expect(work).toBeVisible()
  await expect(work.getByText('Pull request #42',{exact:true})).toHaveCount(1)
  await expect(work).toContainText('Issue #17')
  await expect(work.getByText('Messages reply',{exact:true})).toHaveCount(1)
  await expect(work).toContainText('Messages read blocked')
  await expect(work).toContainText('GitHub read failed')
  await expect(work).not.toContainText(/Verified|Delivered|Acknowledged|#91|👍/)
  await expect(work.getByRole('button')).toHaveCount(0)
  expect(await work.evaluate(el=>el.outerHTML)).not.toContain('hidden-')
  await expect(view.getByRole('region',{name:'Delivery receipts'})).toContainText('No team deliveries')
  await expect(button('Events 12')).toBeVisible()
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  await view.getByLabel('Focus agent',{exact:true}).selectOption('devin')
  await expect(work).toHaveCount(0)
  await button('Clear agent focus').click()
  await expect(work).toBeVisible()
  await button('Pause view').click()
  await page.getByRole('button',{name:'Switch factory'}).click()
  await page.getByRole('dialog').getByText('Open an existing pool',{exact:true}).click()
  await expect(page.getByRole('navigation',{name:'Factory'})).toContainText('Other')
  await visit(page,'Network')
  await expect(button('Events 1')).toBeVisible()
  await expect(work).toHaveCount(0)
  expect(reads).toEqual([])
  expect(errors).toEqual([])
})

test('a trusted factory can see local work before enabling a team network',async({page})=>{
  // The engine observes ordinary emoji and RESULT messages. A tapback supplies no such observation.
  const reply={kind:'writer',state:'idle' as const,open:[],seen:'Answered in Messages',seen_at:Math.floor(Date.now()/1000)-90}
  const first={...reply,talk:'first',reply:'👍'}
  const second={...reply,talk:'second',reply:'RESULT: hidden-text'}
  const {errors,reads}=await mailbox(page,'disabled',{first,second,
    third:{kind:'writer',talk:'third',state:'unseen',open:[]}})
  await expect(page.getByText('No team network yet')).toBeVisible()
  const work=page.getByRole('region',{name:'Teammate work'})
  for(const name of ['first','second'])await expect(work.getByRole('group',{name})).toContainText('Messages reply')
  await expect(work).not.toContainText(/third|👍|RESULT|hidden-|Acknowledged|Verified/)
  await expect(page.getByRole('region',{name:'Agent network'})).toHaveCount(0)
  expect(reads).toEqual([])
  expect(errors).toEqual([])
})

test('repeated observations count once and the paused view keeps its own work',async({page})=>{
  await page.clock.install()
  const checked_at=Math.floor(Date.now()/1000)-120
  const open=Array.from({length:6},(_,i)=>({number:i+1,title:'',url:'https://github.com/example/project/pull/'+(i+1)}))
  const {view,button,errors}=await mailbox(page,'active',{writer:{kind:'writer',state:'working',open,checked_at}})
  const work=view.getByRole('region',{name:'Teammate work'})
  await expect(work.getByText(/^Pull request #/)).toHaveCount(5)
  await work.getByRole('button',{name:'Show 1 more'}).press('Enter')
  await expect(work.getByText(/^Pull request #/)).toHaveCount(6)
  await button('Pause view').click()
  open.splice(0,6,open[0],open[0])
  await page.clock.fastForward(10000)
  await expect(work.getByText(/^Pull request #/)).toHaveCount(6)
  await button('Resume').click()
  await soon(page,async check=>check(work.getByText(/^Pull request #/)).toHaveCount(1))
  await expect(work).toContainText('Pull request #1')
  expect(errors).toEqual([])
})

test('a paused timeline holds its snapshot during reads, warns on missed events and resumes at the current cursor',async({page})=>{
  const {report,view,button,events,polls,errors}=await mailbox(page)
  await button('Pause view').click()
  report.events.push({kind:'memory_forgotten',from:'operator',seq:++report.head,at:report.as_of+1})
  await button('Refresh network').click()
  await expect(button('Resume, 1 new')).toBeVisible()
  await expect(events).not.toContainText('Memory removed')
  await button('Resume, 1 new').click()
  await expect(events).toContainText('Memory removed')
  await button('Pause view').click()
  report.head+=180
  report.events=Array.from({length:128},(_,i)=>({seq:report.head-127+i,at:report.as_of+2,kind:'received',from:'leader',to:'operator'}))
  await button('Refresh network').click()
  await expect(view).toContainText('More events arrived')
  await expect(events).toContainText('Memory removed')
  await button('Resume, 180 new').click()
  await expect(events.getByText('Received',{exact:true})).toHaveCount(24)
  await expect(events.getByTitle(/#193$/)).toBeVisible()
  expect(polls.every(o=>o.op==='bus')).toBe(true)
  expect(errors).toEqual([])
})

test('an untrusted network performs no discovery',async({page})=>{
  const {polls,errors}=await mailbox(page,'untrusted',{writer:{kind:'writer',state:'unseen',closed:true,open:[]}})
  await expect(page.getByRole('region',{name:'Teammate work'})).toHaveCount(0)
  await expect(page.locator('main').getByRole('button',{name:'Review access'})).toBeVisible()
  expect(polls).toEqual([])
  expect(errors).toEqual([])
})

test('an uninitialized network explains team setup without claiming a live stream',async({page})=>{
  const {view,polls,errors}=await mailbox(page,'disabled')
  await expect(page.getByText('No team network yet')).toBeVisible()
  await expect(view).toHaveCount(0)
  expect(polls.length).toBeGreaterThan(0)
  await page.getByRole('button',{name:'Set up a team'}).click()
  await expect(page.getByRole('region',{name:'Team workspace'})).toBeVisible()
  expect(errors).toEqual([])
})

test('a shared computer appears once and every member can find the same measurements',async({page})=>{
  await page.setViewportSize({width:1440,height:1080})
  const {report,button,directory,errors}=await mailbox(page)
  for(const id of ['review','relay','builder'])report.agents.push({id,role:'agent',channel:'grok-bot',provider:'grok',pending:0})
  report.devices=[
    {...report.devices[0],agent:'grok',shared_by:['builder','claude','devin','relay','review'],
      cpu_busy_bps:4215,ram_available_bytes:19*2**30,memory_pressure:'normal',
      swap_used_bytes:2**29,swap_total_bytes:4*2**30},
    {...report.devices[2],shared_by:['relay'],platform:'macos'},
    report.devices[1],
  ]
  await button('Refresh network').click()
  const linux=directory.getByRole('group',{name:'Hosted session, Grok',exact:true})
  const shared=linux.getByRole('button',{name:/^6 agents/})
  await expect(linux).toHaveCount(1)
  await expect(shared).toHaveAttribute('aria-expanded','false')
  await expect(linux).toContainText('42.15%')
  await expect(linux).toContainText('19 GiB')
  await expect(linux).toContainText('Memory pressureNormal')
  await expect(linux).toContainText('512 MiB / 4 GiB')
  await expect(directory.getByText('Hosted session',{exact:true})).toHaveCount(1)
  const mac=directory.getByRole('group',{name:'Cedar, Claude',exact:true})
  await expect(mac).toContainText('2 agents')
  await expect(mac).not.toContainText('Owner')
  await shared.press('Enter')
  await expect(shared).toHaveAttribute('aria-expanded','true')
  const roster=linux.getByRole('group',{name:'Sharing Hosted session'})
  await expect(roster.getByRole('button')).toHaveCount(5)
  if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,'network-shared.png'),animations:'disabled'})
  await roster.getByRole('button',{name:'Focus relay',exact:true}).click()
  await expect(mac).toBeVisible()
  await expect(linux).toContainText('Shared access')
  await expect(directory).not.toContainText('Studio')
  await expect(directory.getByText('42.15%')).toHaveCount(1)
  await linux.getByRole('button',{name:'Focus Grok',exact:true}).click()
  await expect(mac).toHaveCount(0)
  await expect(linux).toHaveCount(1)
  await expect(linux).not.toContainText('Shared access')
  expect(errors).toEqual([])
})

test('editing a hosted computer preserves automatic links and reports a lost update without retrying',async({page})=>{
  await page.setViewportSize({width:760,height:660})
  const {report,view,button,directory,service,deviceOps,errors}=await mailbox(page)
  const id='gb-'+'b'.repeat(32)
  report.agents.push({id:'grok-bot',role:'agent',provider:'grok',channel:'grok-bot',pending:0},
    {id,role:'agent',provider:'grok',channel:'grok-bot',pending:0})
  for(let n=0;n<12;n++)report.agents.push({id:'teammate-'+n,role:'agent',provider:'custom',channel:'mcp',pending:0})
  report.devices=[{agent:'grok-bot',kind:'hosted',platform:'linux',state:'reported',
    observed_at:report.as_of,shared_by:[id,'claude'],manual_shared_by:['claude']}]
  await button('Refresh network').click()
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  const dialog=view.getByRole('dialog')
  await directory.getByRole('button',{name:/Edit links for/}).click()
  const check=(name:string)=>dialog.getByRole('checkbox',{name:'Link '+name,exact:true})
  await expect(check(id)).toBeChecked()
  await expect(check(id)).toBeDisabled()
  await expect(check('claude')).toBeChecked()
  await expect(button('Review links')).toBeDisabled()
  await dialog.getByLabel('Find a member').fill('teammate-10')
  await check('teammate-10').check()
  await button('Review links').click()
  await expect(dialog).toContainText('Claude, teammate-10')
  await expect(dialog).not.toContainText(id)
  await expect(button('Save links')).toBeInViewport()
  expect(await dialog.locator('.body').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(3)
  expect(deviceOps).toEqual([])
  service.record=()=>{throw Error('Private worker detail')}
  await button('Save links').click()
  await expect(dialog.getByRole('alert')).toContainText('Spool does not know whether this was saved')
  await expect(dialog).not.toContainText('Private worker detail')
  await expect(button('Save links')).toBeDisabled()
  expect(deviceOps).toEqual([{op:'busDevice',poolSha256:report.pool_sha256,head:report.head,
    link:{kind:'share',owner:'grok-bot',agents:['claude','teammate-10']}}])
  expect(errors).toEqual([])
})

test('new network activity invalidates a device review, and pausing disables all link changes',async({page})=>{
  await page.clock.install()
  const {report,button,view,deviceOps,errors}=await mailbox(page)
  await button('Pause view').click()
  await expect(button('Link computer')).toBeDisabled()
  await expect(button('Edit links for Devin')).toBeDisabled()
  await button('Resume').click()
  await button('Link computer').click()
  const dialog=view.getByRole('dialog')
  await dialog.getByRole('checkbox',{name:'Link devin'}).check()
  await button('Review links').click()
  await expect(button('Save links')).toBeEnabled()
  report.head++
  await page.clock.fastForward(6000)
  await expect(dialog.getByRole('alert')).toContainText('Something changed meanwhile')
  await expect(button('Save links')).toBeDisabled()
  await button('Cancel').click()
  expect(deviceOps).toEqual([])
  expect(errors).toEqual([])
})

test('large sharing lists stay bounded and narrow views distinguish unavailable, zero and stale metrics',async({page})=>{
  await page.setViewportSize({width:760,height:720})
  const {report,directory,button,view,errors}=await mailbox(page)
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  const shared_by=Array.from({length:210},(_,i)=>'helper-'+i)
  for(const id of shared_by)report.agents.push({id,role:'agent',channel:'grok-bot',provider:'grok',pending:0})
  const device={...report.devices[0],shared_by,cpu_busy_bps:0,ram_available_bytes:0,memory_pressure:'critical' as const,
    swap_used_bytes:0,swap_total_bytes:0}
  report.devices=[device]
  await button('Refresh network').click()
  const hosted=directory.getByRole('group',{name:/Hosted session, Devin/})
  await expect(hosted).toContainText('CPU busy0%')
  await expect(hosted).toContainText('RAM available0 B')
  await expect(hosted).toContainText('Critical')
  await expect(hosted).toContainText('Swap capacity0 B')
  await hosted.getByRole('button',{name:/^211 agents/}).click()
  const roster=hosted.getByRole('group',{name:'Sharing Hosted session'})
  await expect(roster.getByRole('button',{name:/^Focus/})).toHaveCount(6)
  await roster.getByRole('button',{name:'Next'}).click()
  await expect(roster).toContainText('7–12 of 210')
  await expect(roster.getByRole('button',{name:/^Focus/})).toHaveCount(6)
  await expect.poll(()=>view.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  device.observed_at=report.as_of-90
  await button('Refresh network').click()
  await expect(hosted).toContainText('Stale')
  await expect(hosted).not.toContainText('CPU busy')
  await expect(hosted).not.toContainText('GiB')
  device.state='reported'
  await button('Refresh network').click()
  await expect(hosted).toContainText('Reported')
  await expect(hosted).not.toContainText('GiB')
  await expect(hosted).not.toContainText('Critical')
  expect(errors).toEqual([])
})

test('event counts follow the selected kind and a paused cursor cannot revive after a reset',async({page})=>{
  const {report,view,button,events,errors}=await mailbox(page)
  await view.getByLabel('Event kind').selectOption('delivered')
  await expect(button('Events 2')).toBeVisible()
  await view.getByLabel('Focus agent',{exact:true}).selectOption('devin')
  await expect(button('Events 1')).toBeVisible()
  await view.getByLabel('Event kind').selectOption('')
  await button('Clear agent focus').click()
  await button('Pause view').click()
  const current=report.as_of
  report.as_of-=30
  report.head=1
  report.events=[{kind:'received',from:'leader',at:report.as_of,seq:1}]
  await button('Refresh network').click()
  await expect(button('Pause view')).toBeVisible()
  await expect(button('Events 1')).toBeVisible()
  await expect(view).toContainText('Delayed')
  await expect(view).toContainText('Counts reflect that snapshot')
  report.as_of=current
  report.head=20
  report.events=Array.from({length:20},(_,n)=>({seq:n+1,at:current,kind:'received',from:'leader'}))
  await button('Refresh network').click()
  await expect(button('Events 20')).toBeVisible()
  await expect(view).not.toContainText('Delayed')
  await expect(events).not.toContainText('Verified reply')
  expect(errors).toEqual([])
})

test('a late poll for a different factory cannot restore paused activity or old counts',async({page})=>{
  const {report,view,button,polls,errors,block}=await mailbox(page)
  await button('Pause view').click()
  let release!:()=>void
  block.pending=new Promise<void>(resolve=>{release=resolve})
  const initial=polls.length
  report.head+=30
  try{
    await button('Refresh network').click()
    await expect.poll(()=>polls.length).toBeGreaterThan(initial)
    await page.getByRole('button',{name:'Switch factory'}).click()
    await page.getByRole('dialog').getByText('Open an existing pool',{exact:true}).click()
    await expect(page.getByRole('navigation',{name:'Factory'})).toContainText('Other')
    await visit(page,'Network')
    await expect(button('Events 1')).toBeVisible()
  }finally{release()}
  await button('Refresh network').click()
  await expect(button('Pause view')).toBeVisible()
  await expect(button('Deliveries 0')).toBeVisible()
  await expect(button('Events 1')).toBeVisible()
  await expect(view).not.toContainText('Verified reply')
  await expect(view).not.toContainText('Hosted session')
  await expect(view).not.toContainText('30 new')
  expect(errors).toEqual([])
})

test('pausing activity does not extend the lifetime of a device measurement',async({page})=>{
  await page.clock.install()
  const {directory,button,errors}=await mailbox(page)
  const hosted=directory.getByRole('group',{name:/Hosted session, Devin/})
  await expect(hosted).toContainText('32 GiB RAM')
  await button('Pause view').click()
  await page.clock.fastForward(46000)
  await expect(button('Resume')).toBeVisible()
  await expect(hosted).toContainText('Stale')
  await expect(hosted).not.toContainText('GiB')
  expect(errors).toEqual([])
})

test('a delivered Slack thread imports one explicitly selected page at a time and opens the local inbox',async({page})=>{
  await page.clock.install()
  const {report,view,button,service,reads,errors}=await mailbox(page)
  const delivery=report.deliveries[2]
  delivery.replies=1
  await button('Refresh network').click()
  await button('Deliveries 3').click()
  await expect(view).toContainText('1 local reply')
  await expect(button('Check replies')).toHaveCount(1)
  await page.clock.fastForward(6000)
  expect(reads).toEqual([])
  service.check=()=>{
    delivery.replies=12
    return {state:'checked',matched:14,imported:11,more:true,after:'private-cursor',text:'private-body',target:'private-destination'}
  }
  await button('Check replies').click()
  const request={op:'slackReplies',poolSha256:report.pool_sha256,id:'three'}
  await expect(view).toContainText('11 new, 14 matched')
  await expect(view).toContainText('More replies available')
  await expect(view).toContainText('12 local replies')
  await expect(view).not.toContainText('private-')
  expect(reads).toEqual([request])
  service.check=()=>({state:'rate_limited',error:'private-diagnostics'})
  await button('Check next page').click()
  await expect(view.getByRole('alert')).toContainText('Slack rate limit')
  await expect(view).toContainText('More replies available')
  await expect(view).not.toContainText('private-')
  service.check=()=>{
    delivery.replies=13
    return {state:'checked',matched:3,imported:1,more:false}
  }
  await button('Check next page').click()
  await expect(view).toContainText('1 new, 3 matched')
  await expect(view).toContainText('13 local replies')
  await expect(view).not.toContainText('More replies available')
  await expect(view.getByRole('alert')).toHaveCount(0)
  await button('Open thread').click()
  const team=page.getByRole('region',{name:'Team workspace'})
  await expect(team.getByLabel('Local mailbox filter')).toHaveValue('thread')
  await expect(team.getByRole('button',{name:'Read message inbound-local'})).toBeVisible()
  await expect(team.getByRole('button',{name:/^Read message /})).toHaveCount(1)
  await team.getByRole('button',{name:'All replies for me'}).click()
  await expect(team.getByLabel('Local mailbox filter')).toHaveValue('inbox')
  await expect(team.getByRole('button',{name:/^Read message /})).toHaveCount(4)
  await expect(team.getByRole('dialog')).toHaveCount(0)
  expect(reads).toEqual([request,request,request])
  expect(errors).toEqual([])
})

test('Slack checks require current team sharing and confirmed delivery and keep launch guidance local',async({page})=>{
  await page.setViewportSize({width:780,height:650})
  const {report,view,button,service,reads,errors}=await mailbox(page)
  await button('Deliveries 3').click()
  const row=report.deliveries[2]
  report.share_all=false
  await button('Refresh network').click()
  await expect(view).toContainText('Reply checks require team sharing')
  await expect(button('Check replies')).toHaveCount(0)
  report.share_all=true
  row.state='submitted'
  await button('Refresh network').click()
  await expect(button('Check replies')).toHaveCount(0)
  row.state='acknowledged'
  await button('Refresh network').click()
  await expect(button('Check replies')).toBeEnabled()
  await button('Pause view').click()
  await expect(button('Check replies')).toBeDisabled()
  await button('Resume').click()
  const at=report.as_of
  report.as_of-=60
  await button('Refresh network').click()
  await expect(button('Check replies')).toBeDisabled()
  expect(reads).toEqual([])
  report.as_of=at
  await button('Refresh network').click()
  service.check=()=>({state:'missing_oauth',token:'private-grant'})
  await button('Check replies').click()
  await expect(view.getByRole('alert')).toContainText('Set SPOOL_SLACK_TOKEN in the environment that launches Spool')
  await expect(view.getByRole('textbox')).toHaveCount(0)
  await expect(view).not.toContainText('private-')
  await expect.poll(()=>view.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  service.check=()=>{throw Error('private-body')}
  await button('Check replies').click()
  await expect(view.getByRole('alert')).toContainText('Local replies may be incomplete')
  await expect(view).not.toContainText('private-')
  expect(reads).toHaveLength(2)
  expect(errors).toEqual([])
})

test('a Slack follow-up points to its root, and an incomplete check cannot become a complete result',async({page})=>{
  await page.clock.install()
  const {report,view,button,service,reads,errors}=await mailbox(page)
  const root=report.deliveries[2]
  root.id='private-root'
  report.deliveries.push({...root,id:'private-child',thread_root:root.id,at:report.as_of})
  await button('Refresh network').click()
  await button('Deliveries 4').click()
  await expect(view).toContainText('Check replies on the original delivery')
  await expect(view).not.toContainText('private-')
  await expect(button('Check replies')).toHaveCount(1)
  service.check=()=>({state:'checked',matched:0,more:true})
  await button('Check replies').click()
  await expect(view.getByRole('alert')).toContainText('Local replies may be incomplete')
  await expect(button('Check next page')).toHaveCount(0)
  service.check=()=>({state:'checked',matched:15,imported:2,more:true})
  await button('Check replies').click()
  await expect(view).toContainText('2 new, 15 matched')
  await expect(button('Check next page')).toBeEnabled()
  await page.clock.fastForward(302000)
  await expect(view).toContainText('Stale, 2 new')
  await expect(button('Check next page')).toBeDisabled()
  await expect(view).not.toContainText('private-')
  expect(reads).toEqual(Array(2).fill({op:'slackReplies',poolSha256:report.pool_sha256,id:root.id}))
  expect(errors).toEqual([])
})

test('private page position survives revisiting a thread and a failed page never inflates reply counts',async({page})=>{
  await page.setViewportSize({width:800,height:660})
  const {report,view,button,service,reads,errors}=await mailbox(page)
  const row=report.deliveries[2]
  Object.assign(row,{replies:1,checked_at:report.as_of-20,more:true})
  report.mailbox={messages:2045,remaining:3,limit:2048}
  await button('Refresh network').click()
  await button('Deliveries 3').click()
  await expect(view).toContainText('3 of 2,048 spaces left')
  await expect(view).toContainText('Last checked')
  await expect(button('Check next page')).toBeEnabled()
  await button('Open thread').click()
  const team=page.getByRole('region',{name:'Team workspace'})
  await expect(team.getByRole('button',{name:/^Read message /})).toHaveCount(1)
  await expect.poll(()=>team.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  await team.getByRole('button',{name:'Deliveries',exact:true}).click()
  await expect(button('Check next page')).toBeEnabled()
  expect(reads).toEqual([])
  for(const [state,message] of [['mailbox_full','No part of the page was imported'],['page_changed','Another reader updated this thread']]){
    service.check=()=>({state,details:'private-body'})
    await button('Check next page').click()
    await expect(view.getByRole('alert')).toContainText(message)
    await expect(view).toContainText('1 local reply')
    await expect(view).not.toContainText('private-')
  }
  service.check=()=>({state:'checked',matched:1,imported:2,more:false})
  await button('Check next page').click()
  await expect(view.getByRole('alert')).toContainText('Local replies may be incomplete')
  service.check=()=>{
    row.more=false
    row.checked_at=report.as_of
    return {state:'checked',matched:1,imported:0,more:false}
  }
  await button('Check next page').click()
  await expect(view).toContainText('0 new, 1 matched')
  await expect(button('Check replies')).toBeEnabled()
  expect(reads).toEqual(Array(4).fill({op:'slackReplies',poolSha256:report.pool_sha256,id:'three'}))
  expect(errors).toEqual([])
})

function slackAttempt(report:BusReport,submitted=false) {
  const item={id:'reply-draft',agent:'devin',transport:'slack',state:'awaiting_review' as const,
    thread_root:'three',at:report.as_of}
  if(submitted)report.deliveries.push({...item,state:'submitted'})
  else {
    report.outbox=[item]
    report.routes[0].awaiting_review=1
  }
  return {state:'review',agent:item.agent,id:item.id,thread:'1700000000.000003',thread_root:'three',
    channel_name:'agent-reviews',workspace_name:'Workshop',sender_name:'Spool QA',
    target:'C0000000001',workspace:'T0000000001',expect:'e'.repeat(64),sender:'U0000000001',submitted,
    text:'The test suite is green. Can you verify the Linux build in this thread?'}
}

test('drafts outlive queue events and one explicit private Slack review cannot replay a lost post',async({page})=>{
  await page.clock.install()
  const {report,button,view,reads,service,errors}=await mailbox(page)
  const packet=slackAttempt(report)
  // The engine reads the network at each look, on the clock of the page. Without that the page
  // counts it as delayed after 15 seconds, and this test puts the clock forward by 10 of them.
  let ahead=0
  const later=async(ms:number)=>{ahead+=ms;await page.clock.fastForward(ms)}
  Object.defineProperty(report,'as_of',{enumerable:true,get:()=>Math.floor((Date.now()+ahead)/1000)})
  await button('Refresh network').click()
  await button('1 awaiting review').click()
  await expect(button('Deliveries 2')).toBeVisible()
  await expect(view).toContainText('A draft on this computer. Nothing was sent yet.')
  await later(5300)
  expect(reads).toEqual([])
  for(const value of [packet.id,packet.text,packet.target,packet.expect])await expect(view).not.toContainText(value)
  service.review=()=>({...packet,private_token:'unrelated-secret'})
  await button('Review Slack draft').click()
  const dialog=page.getByRole('dialog',{name:'Review Slack reply'})
  await expect(dialog).toContainText(packet.text)
  await expect(dialog).toContainText(packet.target)
  await expect(dialog).toContainText('#agent-reviews')
  await expect(dialog).toContainText('Spool QA')
  await expect(dialog).toContainText(packet.thread)
  await expect(dialog).not.toContainText('unrelated-secret')
  await expect(dialog).not.toContainText(packet.expect)
  await later(5300)
  expect(reads).toEqual([{op:'slackReview',poolSha256:report.pool_sha256,id:packet.id}])
  if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,'slack-reply-review.png')})
  service.confirm=()=>{
    report.deliveries.push({...report.outbox![0],state:'submitted'})
    report.outbox=[]
    report.routes[0].awaiting_review=0
    throw Error('unrelated-secret')
  }
  await button('Continue to confirmation').click()
  await expect(dialog.getByRole('alert')).toContainText('Spool will not resend')
  await expect(dialog).not.toContainText('unrelated-secret')
  await expect(button('Continue to confirmation')).toHaveCount(0)
  await button('Done').click()
  await expect(view).not.toContainText(packet.text)
  await expect(button('Review Slack receipt')).toBeVisible()
  await later(6000)
  expect(reads.slice(1)).toEqual([{op:'slackConfirm',poolSha256:report.pool_sha256,id:packet.id,
    expect:packet.expect,sender:packet.sender}])
  expect(errors).toEqual([])
})

test('a held Slack page directs the operator to timestamp-only recovery of the same message',async({page})=>{
  const {button,view,report,service,reads,errors}=await mailbox(page)
  const packet=slackAttempt(report,true)
  await button('Refresh network').click()
  await button('Deliveries 4').click()
  service.check=()=>({state:'reconcile_required',id:packet.id,check_local_receipt:true})
  await button('Check replies').click()
  await expect(view).toContainText('Verify that receipt')
  service.review=()=>packet
  await button('Review held receipt').click()
  const dialog=page.getByRole('dialog',{name:'Verify a Slack receipt'})
  await expect(dialog).toContainText('never posts')
  await expect(button('Continue to confirmation')).toHaveCount(0)
  const submit=button('Verify existing message')
  await expect(submit).toBeDisabled()
  const input=dialog.getByRole('textbox')
  await input.fill('invalid-time')
  await expect(submit).toBeDisabled()
  await input.fill('1711111111.000234')
  service.confirm=()=>{
    report.deliveries.find(row=>row.id===packet.id)!.state='delivered'
    return {state:'delivered',more:'unrelated-secret'}
  }
  await submit.click()
  await expect(dialog).toContainText('Slack delivery verified')
  await expect(dialog).not.toContainText('unrelated-secret')
  await button('Done').click()
  await expect(view).toContainText('Receipt verified. Check replies to continue.')
  await expect(view).not.toContainText('Verify that receipt')
  await expect(button('Review held receipt')).toHaveCount(0)
  expect(reads.map(r=>r.op)).toEqual(['slackReplies','slackReview','slackConfirm'])
  expect(reads[2]).toEqual({op:'slackConfirm',poolSha256:report.pool_sha256,id:packet.id,
    expect:packet.expect,sender:packet.sender,timestamp:'1711111111.000234'})
  service.check=()=>({state:'checked',matched:1,imported:0,more:false})
  await button('Check replies').click()
  await expect(view).toContainText('0 new, 1 matched')
  await expect(view).not.toContainText('Receipt verified. Check replies to continue.')
  expect(reads.map(r=>r.op)).toEqual(['slackReplies','slackReview','slackConfirm','slackReplies'])
  expect(errors).toEqual([])
})

test('only the original held reply can clear a warning after another client verifies it',async({page})=>{
  const {button,view,report,service,reads,errors}=await mailbox(page)
  const packet=slackAttempt(report,true)
  const attempt=report.deliveries.find(d=>d.id===packet.id)!
  await button('Refresh network').click()
  await button('Deliveries 4').click()
  service.check=()=>({state:'reconcile_required',id:packet.id,check_local_receipt:true})
  await button('Check replies').click()
  await expect(button('Review held receipt')).toBeEnabled()
  Object.assign(attempt,{state:'delivered',agent:'claude'})
  await button('Refresh network').click()
  await expect(button('Review held receipt')).toHaveCount(0)
  await expect(view).toContainText('Verify that receipt')
  Object.assign(attempt,{state:'acknowledged',agent:packet.agent})
  await button('Refresh network').click()
  await expect(view).not.toContainText('Verify that receipt')
  await expect(view).toContainText('Receipt verified. Check replies to continue.')
  expect(reads.map(r=>r.op)).toEqual(['slackReplies'])
  expect(errors).toEqual([])
})

test('oversized Slack drafts remain readable without offering confirmation',async({page})=>{
  const {button,report,service,reads,errors}=await mailbox(page)
  const packet=slackAttempt(report)
  await button('Refresh network').click()
  await button('Deliveries 4').click()
  const dialog=page.getByRole('dialog',{name:'Review Slack reply'})
  const text='x'.repeat(4001)
  for(const answer of [{...packet,text,issue:'message_too_long',sender:undefined},{...packet,text},
    {...packet,text:'🥝'.repeat(1025)}]){
    service.review=()=>answer
    await button('Review Slack draft').click()
    await expect(dialog.getByRole('alert')).toContainText('4,000 characters')
    await expect(dialog.locator('pre')).toHaveText(answer.text)
    await expect(button('Continue to confirmation')).toHaveCount(0)
    await button('Close').click()
  }
  service.review=()=>({...packet,text:'x'.repeat(3999)+'🥝'})
  await button('Review Slack draft').click()
  await expect(button('Continue to confirmation')).toBeEnabled()
  expect(reads.map(r=>r.op)).toEqual(Array(4).fill('slackReview'))
  expect(errors).toEqual([])
})

test('Slack access loss and stale or redirected reviews keep approval unavailable',async({page})=>{
  await page.clock.install()
  const {button,report,service,reads,errors}=await mailbox(page)
  const packet=slackAttempt(report)
  const dialog=page.getByRole('dialog',{name:'Review Slack reply'})
  await button('Refresh network').click()
  await button('Deliveries 4').click()
  for(const fake of [{sender:null,issue:'missing_oauth'},{sender:null,issue:'different_sender'},
    {thread_root:'unrelated'},{submitted:true},{id:'another'}]){
    service.review=()=>({...packet,...fake})
    await button('Review Slack draft').click()
    await expect(dialog.getByRole('alert')).toBeVisible()
    await expect(button('Continue to confirmation')).toHaveCount(0)
    if('sender' in fake)await expect(dialog).toContainText(packet.text)
    else await expect(dialog).not.toContainText(packet.text)
    await dialog.getByRole('button',{name:'Close',exact:true}).click()
  }
  service.review=()=>packet
  await button('Review Slack draft').click()
  await expect(button('Continue to confirmation')).toBeEnabled()
  report.share_all=false
  await page.clock.fastForward(5500)
  await expect(dialog.getByRole('alert')).toContainText('out of date')
  await expect(dialog).not.toContainText(packet.text)
  await expect(button('Continue to confirmation')).toBeDisabled()
  await page.keyboard.press('Escape')
  await expect(dialog).toHaveCount(0)
  await expect(button('Review Slack draft')).toHaveCount(0)
  expect(reads.every(r=>r.op==='slackReview')).toBe(true)
  expect(errors).toEqual([])
})
