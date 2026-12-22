import { type Page } from '@playwright/test'
import { expect, test } from './app'
import type { Operation, Snapshot, TopologyEdge, TopologyNode, TopologyReport, Worker } from '../src/types'

function graph(now:number,refreshed:boolean,count:number){
  const nodes:TopologyNode[]=[]
  const edges:TopologyEdge[]=[]
  const add=(id:string,label:string,state:string,other:Partial<TopologyNode>={})=>
    nodes.push({id,label,state,kind:id.split(':')[0],evidence:[],...other})
  const edge=(from:string,to:string,relation:string)=>edges.push({from,to,relation})
  add('host:cedar','Cedar','connected')
  add('host:studio','Studio','observed')
  add('worker:devin','Devin CLI','available',{provider:'devin',evidence:['Writer · 3 units per call']})
  add('worker:local','Ollama','configured',{provider:'ollama'})
  add('model:swe','SWE 2.1 High','observed',{provider:'devin',evidence:['Qualified model']})
  add('account:devin','Devin Pro','configured',{provider:'devin',reset_at:now+86500})
  add('window:week','Weekly','observed',{remaining_bps:refreshed?0:7433,observed_at:now-23,reset_at:now+800})
  add('window:past','Old reading','stale',{remaining_bps:9120,observed_at:now-2500})
  add('cloud:grok','Grok Build','documented',{provider:'grok',evidence:['Cloud option']})
  add('computer:use','Computer use','unverified',{provider:'claude'})
  add('agent:lead','Lead','running',{provider:'codex'})
  add('team:pair','Pair','configured')
  add('channel:swe','SWE','observed')
  add('session:private-reference','Pending reservation','active',{evidence:['Unsettled reservation']})
  add('tool:devin','Devin Inspector','detected',{provider:'devin',evidence:['Signed in on this machine']})
  edge('tool:devin','host:studio','local_cli_on')
  add('computer:agent:grok-bot','Grok Bot · hosted computer','observed',{provider:'grok'})
  for(const bot of ['First','Second']){
    add('agent:'+bot,bot,'observed',{provider:'grok'})
    edge('agent:'+bot,'computer:agent:grok-bot','shares_computer')
  }
  edge('worker:devin','host:cedar','launched_from')
  edge('worker:local','host:studio','runs_on')
  edge('worker:devin','model:swe','qualified_for')
  edge('worker:devin','account:devin','draws_from')
  edge('account:devin','window:week','limited_by')
  edge('account:devin','window:past','limited_by')
  edge('agent:lead','worker:devin','delegates_to')
  add('agent:reviewer','Reviewer','configured',{provider:'custom'})
  add('agent:codex','Codex','configured',{provider:'custom'})
  add('worker:codex','Custom command','configured')
  edge('agent:reviewer','worker:codex','operates')
  edge('agent:codex','worker:codex','delegates_to')
  edge('team:pair','agent:lead','includes')
  edge('worker:devin','computer:use','executes_in')
  edge('worker:devin','channel:swe','follows')
  edge('session:private-reference','account:devin','reserves')
  for(let i=0;i<count;i++){
    const label='Helper '+String(i).padStart(3,'0')
    add('worker:'+i,label,'configured')
    edge('worker:'+i,'host:studio','runs_on')
  }
  return {nodes,edges}
}

async function boot(page:Page,count=0,trusted=true,prepare?:(s:Snapshot)=>void){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:false,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    model_sources:[],recovery_windows:[],windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  prepare?.(snapshot)
  const calls:Operation[]=[]
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('topologyFixture',(frame:{token:string;request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted,allIn:snapshot.all_in,autoRefresh:false,rolling:[]}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op!=='topology'){errors.push(r.op);return null}
    calls.push(r)
    const report:TopologyReport={version:1,as_of:now,pool_sha256:hash,...graph(now,r.refresh,count)}
    return report
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {topologyFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.topologyFixture(frame)
    }}})
  })
  await page.goto('/')
  return {calls,errors,snapshot}
}

async function explore(page:Page,count=0,trusted=true){
  const {calls,errors}=await boot(page,count,trusted)
  await page.getByRole('navigation').getByRole('button',{name:'Agents',exact:true}).click()
  await page.getByRole('button',{name:'Topology',exact:true}).click()
  const map=page.getByRole('region',{name:'Agent topology'})
  const info=map.getByRole('region',{name:'Node evidence'})
  const button=(name:string)=>map.getByRole('button',{name,exact:true})
  const visit=(label:string)=>map.getByRole('button',{name:'Focus '+label+' · '}).click()
  if(trusted){
    await expect(map).toBeVisible()
    expect(calls).toEqual([{op:'topology',refresh:false}])
  }
  return {map,info,button,visit,calls,errors,search:map.getByLabel('Search topology')}
}

function fleet(s:Snapshot){
  const funding={free_slots:1,funded:2,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}
  const worker:Worker={group:'shared',billing:'subscription',peer:null,remote:false,windows:[],probe:true,
    state:'ready',blocked:null,model:null,channel:null,capabilities:[],slot_limit:2,units:1,context_bytes:4096,
    observation:{state:'available',evidence:'worker_ready',checked_at:s.as_of-1},funding}
  s.live=true
  s.all_in=true
  s.workers={
    cli:worker, // Old snapshots can omit target entirely.
    devin:{...worker,target:{kind:'vm',provider:'devin',accelerator:'T4'},capabilities:['T4']},
    reviewer:{...worker,peer:'Studio',remote:true,target:{kind:'hosted_session',provider:'example'}},
  }
  s.groups.shared={active:1,slots:2,used:0,limit:2,billing:'subscription',windows:[],expires_at:null,paused_until:null}
  s.actions.review={readers:[],writer:'devin'}
  s.eligible_actions.review=funding
}

test('launch hosts, execution targets and shared slots stay distinct in the fleet and worker details',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  await page.clock.install()
  const {calls,errors}=await boot(page,0,true,fleet)
  const chart=page.getByRole('region',{name:'Fleet topology'})
  const details=page.getByRole('dialog')
  await expect(page.getByText('3 workers across 2 launch hosts')).toBeVisible()
  await expect(chart.getByRole('button',{name:/This computer.*2 workers/})).toBeVisible()
  await expect(chart.getByRole('button',{name:/Studio.*1 worker/})).toBeVisible()
  await expect(chart.getByRole('button',{name:/reviewer.*Hosted session · Example/})).toBeVisible()
  await chart.getByRole('button',{name:'Groups',exact:true}).click()
  await expect(chart.getByRole('button',{name:/shared.*1 \/ 2 slots in use/})).toHaveCount(1)
  await chart.getByRole('button',{name:/^cli/}).click()
  await expect(details).not.toContainText('Execution target')
  await details.getByRole('button',{name:'Close'}).click()
  await chart.getByRole('button',{name:/Devin.*VM · Devin.*Ready/}).press('Enter')
  await expect(details).toContainText('Launch hostThis computer')
  await expect(details).toContainText('Execution targetVM · Devin')
  await expect(details).toContainText('Group slots1 of 2 free')
  await expect(details).toContainText('T4 · Matched by probe')
  await page.clock.fastForward(30_000)
  await expect(details).toContainText('T4 · Unconfirmed')
  await expect(details).not.toContainText('CapabilitiesT4')
  await expect(details.getByText('Unverified',{exact:true})).toBeVisible()
  await details.getByRole('button',{name:'Close'}).click()
  await chart.getByRole('button',{name:'Open agents'}).click()
  await page.getByLabel('Filter agents').fill('VM')
  await expect(page.getByRole('button',{name:/Devin.*VM · Devin.*T4 requested.*Via.*1 free group slot/})).toHaveCount(1)
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('a detected CLI, mismatched target or cached observation cannot confirm hardware',async({page})=>{
  const {snapshot,errors}=await boot(page,0,true,s=>{
    fleet(s)
    s.workers.devin.observation={state:'available',evidence:'cli_present',checked_at:s.as_of}
  })
  const chart=page.getByRole('region',{name:'Fleet topology'})
  await chart.getByRole('button',{name:/Devin.*Unverified/}).click()
  const details=page.getByRole('dialog')
  await expect(details).toContainText('T4 · Unconfirmed')
  snapshot.workers.devin.observation={state:'unknown',evidence:'target_unconfirmed',checked_at:snapshot.as_of}
  await page.reload()
  await chart.getByRole('button',{name:/Devin.*Unknown/}).click()
  await expect(details).toContainText('T4 · Unconfirmed')
  snapshot.live=false
  snapshot.workers.devin.observation=snapshot.workers.cli.observation
  await page.reload()
  await chart.getByRole('button',{name:/Devin.*Unverified/}).click()
  await expect(details).toContainText('T4 · Unconfirmed')
  expect(errors).toEqual([])
})

test('one hosted computer can have several bots and a CLI sign-in alone adds no worker links',async({page})=>{
  const {map,info,button,errors}=await explore(page)
  const kind=map.getByLabel('Node type')
  await kind.selectOption('computer')
  await button('Computer use · Grok Bot · hosted computer').click()
  await expect(map.getByRole('button',{name:/→ shares computer → Grok Bot/})).toHaveCount(2)
  await expect(map.getByRole('button',{name:/^Computer use · Grok Bot/})).toHaveCount(1)
  await kind.selectOption('tool')
  await expect(info).toContainText('Signed in on this machine')
  await expect(map.getByRole('button',{name:/^Focus /})).toHaveCount(1)
  await expect(map.getByRole('button',{name:/Devin Inspector → local cli on → Studio/})).toBeVisible()
  expect(errors).toEqual([])
})

test('trace a team, worker, model and budget without inferring access or exposing raw graph IDs',async({page})=>{
  const {map,info,button,visit,calls,errors}=await explore(page)
  await map.getByLabel('Node type').selectOption('team')
  await visit('Lead')
  await visit('Devin CLI')
  await expect(info).toContainText('Writer · 3 units per call')
  await expect(info.locator('[data-brand=devin]')).toBeVisible()
  await expect(map.getByRole('button',{name:/Devin CLI → launched from → Cedar/})).toHaveCount(1)
  await expect(map.getByRole('button',{name:/Lead → delegates to → Devin CLI/})).toHaveCount(1)
  await expect(map.getByRole('button',{name:/Focus Devin Inspector/})).toHaveCount(0)
  await visit('SWE 2.1 High')
  await expect(info).toContainText('Qualified model')
  await button('Back to previous node').click()
  await visit('Devin Pro')
  await expect(info).toContainText('Expires ')
  await visit('Old reading')
  await expect(map).not.toContainText('91.2%')
  await expect(info).toContainText('Refresh before relying on this reading.')
  await button('Back to previous node').click()
  await visit('Weekly')
  await expect(info).toContainText('74.33% remaining')
  await button('Refresh topology').click()
  await expect(info).toContainText('0% remaining')
  await expect(info).toContainText('Resets in ')
  expect(calls.at(-1)).toEqual({op:'topology',refresh:true})
  await map.getByLabel('Node state').selectOption('documented')
  await expect(info).toContainText('Grok Build')
  await expect(info).toContainText('Documented support alone')
  await expect(map).toContainText('No relationships in this report')
  await button('Reset filters').click()
  await map.getByLabel('Node type').selectOption('session')
  await expect(info).toContainText('Unsettled reservation')
  await expect(map).not.toContainText('private-reference')
  expect(errors).toEqual([])
})

test('a provider or explicit worker binding supplies the icon independently of the agent display name',async({page})=>{
  const {map,errors}=await explore(page)
  await map.getByLabel('Node type').selectOption('agent')
  const directory=map.getByRole('group',{name:'Topology directory'})
  const agent=(label:string)=>directory.getByRole('button',{name:'Agent · '+label,exact:true})
  await expect(agent('Lead').locator('[data-brand=codex]')).toBeVisible()
  await expect(agent('Reviewer').locator('[data-brand=codex]')).toBeVisible()
  await expect(agent('Codex').locator('svg.lucide-bot')).toBeVisible()
  await expect(agent('Codex').locator('[data-brand]')).toHaveCount(0)
  expect(errors).toEqual([])
})

test('bounded directory and graph pages support search, keyboard traversal and compact themes',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  const {map,info,button,search,errors}=await explore(page,330)
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  await expect(map.getByRole('group',{name:'Topology directory'}).locator('button[aria-pressed]')).toHaveCount(8)
  await button('Next nodes').click()
  await expect(button('Previous nodes')).toBeEnabled()
  await search.fill('studio')
  await expect(info).toContainText('Studio')
  await expect(map.getByRole('button',{name:/^Focus /})).toHaveCount(8)
  await button('Next links').click()
  const target=map.getByRole('button',{name:/^Focus Helper 008/})
  await target.press('Enter')
  await expect(info).toContainText('Helper 008')
  await button('Back to previous node').click()
  await expect(target).toBeVisible()
  await expect(search).toHaveValue('studio')
  await search.fill('helper 329')
  await expect(info).toContainText('Helper 329')
  await search.fill('qualified for')
  await expect(map).toContainText('2 nodes')
  await search.fill('unknown service')
  await expect(map).toContainText('No matching nodes')
  await search.press('Escape')
  await expect(map.getByLabel('Node state')).toHaveValue('')
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('an unreviewed factory never starts topology discovery',async({page})=>{
  const {calls,errors}=await explore(page,0,false)
  await expect(page.getByText('Inspect a trusted pool')).toBeVisible()
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})
