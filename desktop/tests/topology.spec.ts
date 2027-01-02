import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import type { ComputeReport, ComputeSample } from '../src/Compute'
import type { Operation, Snapshot, TopologyEdge, TopologyNode, TopologyReport, Worker } from '../src/types'

function graph(now:number,refreshed:boolean,channels:string[]){
  const nodes:TopologyNode[]=[]
  const edges:TopologyEdge[]=[]
  const add=(id:string,label:string,state:string,other:Partial<TopologyNode>={})=>
    nodes.push({id,label,state,kind:id.split(':')[0],evidence:[],...other})
  const edge=(from:string,to:string,relation:string)=>edges.push({from,to,relation})
  add('host:local','This computer','observed',{observed_at:now-9,evidence:['12% CPU · 12 threads']})
  add('host:Studio','Studio','stale',{observed_at:now-90000})
  add('worker:devin','devin','available',{provider:'devin'})
  add('worker:reviewer','reviewer','configured')
  add('model:swe','SWE 2.1 High','observed',{provider:'devin'})
  add('account:shared','Devin Pro','configured',{provider:'devin',reset_at:now+86500})
  add('window:week','Weekly','observed',{remaining_bps:refreshed?0:7433,observed_at:now-23,reset_at:now+800})
  add('window:past','Old reading','stale',{remaining_bps:9120,observed_at:now-2500})
  add('cloud:grok','Grok Build','documented',{provider:'grok',evidence:['Cloud option']})
  add('team:project','Pair','configured')
  add('session:private-reference','Pending reservation','active',{evidence:['Unsettled reservation']})
  add('tool:local:devin','devin','signed_in',{provider:'devin',surface:'cli'})
  add('tool:Studio:codex','codex','signed_out',{provider:'codex',surface:'cli'})
  add('tool:local:connector:anthropic','anthropic','detected',{provider:'anthropic',surface:'sdk',evidence:['python sdks']})
  add('key:local:XAI_API_KEY','XAI_API_KEY','configured',{provider:'xai',surface:'api',evidence:['Kept in the Spool vault']})
  add('computer:agent:grok-bot','Grok Bot · hosted computer','observed',{provider:'grok'})
  for(const bot of ['First','Second']){
    add('agent:gb-'+bot,bot,'observed',{provider:'grok',surface:'agent'})
    edge('agent:gb-'+bot,'computer:agent:grok-bot','shares_computer')
  }
  add('agent:helper','Helper','configured',{provider:'custom',surface:'agent'})
  add('agent:codex','Codex','configured',{provider:'custom',surface:'agent'})
  for(const id of channels){
    add('channel:'+id,id,'configured')
    add('agent:over-'+id,'Over '+id,'configured',{provider:id==='duet'?'anthropic':'openai',surface:'agent'})
    edge('agent:over-'+id,'channel:'+id,'uses')
  }
  edge('agent:helper','worker:devin','operates')
  edge('agent:codex','team:project','member_of')
  edge('agent:helper','team:project','member_of')
  edge('worker:devin','host:local','launched_from')
  edge('worker:reviewer','host:Studio','runs_on')
  edge('worker:devin','tool:local:devin','uses')
  edge('worker:devin','model:swe','uses')
  edge('worker:devin','account:shared','draws_from')
  edge('account:shared','window:week','limited_by')
  edge('account:shared','window:past','limited_by')
  edge('session:private-reference','account:shared','reserves')
  edge('tool:local:devin','host:local','installed_on')
  edge('tool:Studio:codex','host:Studio','installed_on')
  edge('tool:local:connector:anthropic','host:local','installed_on')
  return {nodes,edges}
}

function fleet(s:Snapshot){
  const funding={free_slots:1,funded:2,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}
  const worker:Worker={group:'shared',billing:'subscription',peer:null,remote:false,windows:[],probe:true,
    state:'ready',blocked:null,model:null,capabilities:[],slot_limit:2,units:1,context_bytes:4096,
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

async function boot(page:Page,prepare:(s:Snapshot)=>void=fleet,trusted=true,channels:string[]=[],compute?:(now:number,hash:string)=>ComputeReport,
  addNodes?:(report:TopologyReport)=>void){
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
  prepare(snapshot)
  const calls:Operation[]=[]
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('topologyFixture',(frame:{token:string;request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted,allIn:snapshot.all_in,autoRefresh:false}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op==='models')return {work:[]}
    if(r.op==='keys'&&trusted)return {keys:[],accounts:[]}
    if(r.op==='compute')return compute?compute(now,hash):{version:1,as_of:now,pool_sha256:hash,machines:{}}
    if(r.op!=='topology'&&r.op!=='integrations'){errors.push(r.op);return null}
    calls.push(r)
    if(r.op==='integrations')return null
    const report:TopologyReport={version:1,as_of:now,pool_sha256:hash,...graph(now,r.refresh,channels)}
    addNodes?.(report)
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
  const map=page.getByRole('group',{name:/^Fleet map/}),sheet=page.getByRole('dialog')
  const spot=(name:RegExp)=>map.getByRole('button',{name})
  const row=(name:string)=>page.locator('.rsRow',{has:page.getByRole('button',{name,exact:true})})
  const open=(name:string)=>row(name).locator('.rsName').click()
  const close=()=>sheet.getByRole('button',{name:'Close'}).click()
  const tie=(name:RegExp)=>sheet.locator('.ties').getByRole('button',{name})
  return {calls,errors,snapshot,map,sheet,spot,row,open,close,tie}
}

test('launch hosts, execution targets and shared slots stay distinct on the map and in the details',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  await page.clock.install()
  const {calls,errors,spot,sheet,row,open,close}=await boot(page)
  await expect(page.getByText('1 agent on 1 computer and 2 agents configured for cloud execution. 3 ready.')).toBeVisible()
  await expect(spot(/^This computer, 1 agent/)).toBeVisible()
  await expect(spot(/^Studio,/)).toHaveCount(0)
  await expect(spot(/^Cloud execution target, Devin VM · T4, launch host This computer/)).toBeVisible()
  await expect(spot(/^Cloud execution target, Example hosted session, launch host Studio/)).toBeVisible()
  await expect(spot(/^Example hosted session, launch host Studio, Ready/)).toBeVisible()
  expect(calls).toEqual([])
  await spot(/^Devin VM · T4, launch host This computer/).press('Enter')
  await expect(page.getByRole('searchbox',{name:'Filter accounts'})).toHaveValue('"Devin VM · T4"')
  await expect(page.locator('.rsRow')).toHaveCount(1)
  await open('Devin')
  await expect(sheet).toContainText('Launch hostThis computer')
  await expect(sheet).toContainText('Execution targetDevin VM')
  await expect(sheet).toContainText('Shares limits withclireviewer')
  await expect(sheet).toContainText('Subscription · configured VM target')
  await expect(sheet).toContainText('Configured group slots2')
  await expect(sheet).toContainText('Reserved group places1')
  await expect(sheet).toContainText('Effective group places1 of 2 free')
  await expect(sheet).toContainText('Estimated funded calls2')
  await expect(sheet).toContainText('T4, matched by probe')
  await page.clock.fastForward(30_000)
  await expect(sheet).toContainText('T4, unconfirmed')
  await expect(sheet).not.toContainText('CapabilitiesT4')
  await expect(sheet.getByText('Unverified',{exact:true})).toBeVisible()
  await close()
  await page.getByRole('button',{name:'Clear filters'}).click()
  await open('cli')
  await expect(sheet).toContainText('Subscription on this computer')
  await expect(sheet).not.toContainText('Execution target')
  await close()
  await expect(row('reviewer')).toContainText('Studio')
  await open('reviewer')
  await expect(sheet).toContainText('Subscription · configured hosted session target')
  await expect(sheet).toContainText('Launch hostStudio')
  await close()
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('the leader hears of your own computers and not of hosted ones, which its map does not have',async({page})=>{
  const {errors,open,sheet}=await boot(page)
  await visit(page,'Everything')
  const tag=page.locator('.leader .looking span')
  const ask=async(name:string)=>{
    await open(name)
    await expect(sheet).toBeVisible()
    await page.keyboard.press('ControlOrMeta+l')
    await expect(sheet).toHaveCount(0)
    await expect(page.getByLabel('Message the leader')).toBeFocused()
  }
  await ask('Grok Bot · hosted computer')
  await expect(tag).toHaveCount(0)
  await ask('Studio')
  await expect(tag).toHaveText('Studio')
  await expect(tag).toHaveAttribute('title','computer:Studio')
  await ask('This computer')
  await expect(tag).toHaveAttribute('title','computer:local')
  expect(errors).toEqual([])
})

test('a detected provider cloud capability explains separate setup without claiming a configured session',async({page})=>{
  const {calls,errors,sheet,close}=await boot(page,fleet,true,[],undefined,report=>{
    report.nodes.push(
      {id:'cloud:codex',kind:'cloud',label:'Codex cloud',provider:'codex',state:'detected',observed_at:report.as_of-1,evidence:['CLI feature on Studio']},
      {id:'cloud:target:reviewer',kind:'cloud',label:'Reviewer cloud target',provider:'codex',state:'configured',evidence:[]})
    report.edges.push({from:'tool:Studio:codex',to:'cloud:codex',relation:'advertises'},
      {from:'worker:reviewer',to:'cloud:target:reviewer',relation:'executes_in'})
  })
  await visit(page,'Everything')
  const find=page.getByRole('searchbox',{name:'Filter accounts'})
  await find.fill('codex cloud')
  await page.getByRole('button',{name:'Cloud Codex cloud'}).click()
  await expect(sheet).toContainText('A CLI on one of your computers advertises this feature.')
  await expect(sheet).toContainText('A separate hosted worker must be declared')
  await expect(sheet).toContainText('not a configured route, live session or account authorization')
  await expect(sheet).toContainText('uses subscription billing')
  await expect(sheet).toContainText('Track the plan limits and check paid overflow')
  await page.evaluate(()=>Object.defineProperty(navigator,'clipboard',{value:{writeText:async(text:string)=>{document.title=text}}}))
  await sheet.getByRole('button',{name:'Copy hosted session setup guide'}).click()
  await expect(page).toHaveTitle('https://spoolsf.com/docs/hosted#sessions-in-the-cloud')
  await close()
  await find.fill('grok build')
  await page.getByRole('button',{name:'Cloud Grok Build'}).click()
  await expect(sheet).toContainText('Nothing here shows that it is set up.')
  await expect(sheet).toContainText('uses credit billing')
  await expect(sheet).toContainText('does not establish included personal usage')
  await close()
  await find.fill('reviewer cloud target')
  await page.getByRole('button',{name:'Cloud Reviewer cloud target'}).click()
  await expect(sheet.getByRole('button',{name:'Copy hosted session setup guide'})).toHaveCount(0)
  await expect(sheet).not.toContainText('Nothing here shows that it is set up.')
  await close()
  expect(calls.filter(r=>'refresh' in r&&r.refresh)).toEqual([])
  expect(errors).toEqual([])
})

test('a detected CLI, mismatched target or cached observation cannot confirm hardware',async({page})=>{
  const {snapshot,errors,spot,sheet}=await boot(page,s=>{
    fleet(s)
    s.workers.devin.observation={state:'available',evidence:'cli_present',checked_at:s.as_of}
  })
  const details=async(state:string)=>{
    await expect(spot(new RegExp('^Devin VM.*'+state))).toBeVisible()
    await visit(page,'Devin')
    await expect(sheet).toContainText('T4, unconfirmed')
  }
  await details('Unverified')
  snapshot.workers.devin.observation={state:'unknown',evidence:'target_unconfirmed',checked_at:snapshot.as_of}
  await page.reload()
  await details('Unknown')
  snapshot.live=false
  snapshot.workers.devin.observation=snapshot.workers.cli.observation
  await page.reload()
  await details('Unverified')
  expect(errors).toEqual([])
})

test('what is on a computer shows once, as what it is, with the state it reports',async({page})=>{
  const {calls,errors,sheet,row,open,close,tie}=await boot(page)
  await visit(page,'Everything')
  await expect(row('xAI key')).toContainText('API key')
  await expect(page.getByText('Check now also finds')).toHaveCount(0)
  await expect(row('xAI key')).toContainText('Not in use')
  await expect(row('Anthropic SDK')).toContainText('Python')
  await expect(row('Codex').filter({hasText:'CLI'})).toContainText('Needs sign-in')
  await expect(row('First')).toContainText('Persistent agent')
  // The Devin tool belongs to the agent that uses it.
  await expect(page.locator('.rsRow',{hasText:'Devin'})).toHaveCount(1)
  await open('xAI key')
  await expect(sheet).toContainText('Spool shows only the name of a key, never its value.')
  await close()
  await row('Codex').filter({hasText:'CLI'}).locator('.rsName').click()
  await expect(sheet).toContainText('Sign in again in a terminal on Studio')
  await expect(sheet.locator('code')).toHaveText('codex login --device-auth')
  await close()
  await open('Grok Bot · hosted computer')
  await expect(tie(/Shares a computer with/)).toHaveCount(2)
  await close()
  await open('Studio')
  await expect(sheet).toContainText('This reading is old.')
  await expect(tie(/^Runs reviewer/)).toBeVisible()
  expect(calls).toEqual([{op:'topology',refresh:false}])
  expect(errors).toEqual([])
})

test('a dot and Duet are known by the channel only they have, and nobody asks for the model of a dot',async({page})=>{
  const {errors,row}=await boot(page,fleet,true,['dot','duet','slack'])
  await visit(page,'Everything')
  for(const [id,mark,says] of [['dot','chatgpt-dot','Model chosen by OpenAI'],['duet','claude-duet','Claude Duet'],['slack','openai','Slack']]){
    await expect(row('Over '+id)).toContainText(says)
    await expect(row('Over '+id)).toHaveAttribute('data-thread',mark)
  }
  expect(errors).toEqual([])
})

test('details lead from a team to an agent, its account and its allowances without exposing raw IDs',async({page})=>{
  const {calls,errors,sheet,open,close,tie}=await boot(page)
  await visit(page,'Everything')
  const find=page.getByRole('searchbox',{name:'Filter accounts'})
  await find.fill('pair')
  await page.getByRole('button',{name:'Team Pair'}).click()
  await tie(/^Has member Helper/).click()
  await expect(sheet.locator('.between [data-brand=devin]')).toBeVisible()
  await tie(/^Works through Devin/).click()
  await expect(sheet).toContainText('Launch host')
  await tie(/^Draws from Devin Pro/).click()
  await expect(sheet).toContainText('Ends in ')
  await expect(sheet).not.toContainText('private-reference')
  await tie(/^Limited by Old reading/).click()
  await expect(sheet).not.toContainText('91.2%')
  await expect(sheet).toContainText('This reading is old.')
  await tie(/^Limits Devin Pro/).click()
  await tie(/^Limited by Weekly/).click()
  await expect(sheet).toContainText('74.33% left')
  await close()
  await page.getByRole('button',{name:'Check now'}).click()
  // What is installed is read first, so the report that follows knows it.
  await expect.poll(()=>calls.filter(c=>'refresh' in c&&c.refresh)).toEqual([{op:'integrations',refresh:true},{op:'topology',refresh:true}])
  await find.fill('weekly')
  await page.getByRole('button',{name:'Window Weekly'}).click()
  await expect(sheet).toContainText('0% left. Resets in ')
  await close()
  await find.fill('grok build')
  await page.getByRole('button',{name:'Cloud Grok Build'}).click()
  await expect(sheet).toContainText('Nothing here shows that it is set up.')
  await close()
  await find.fill('unknown service')
  await expect(page.getByText('Nothing matches')).toBeVisible()
  await page.getByRole('button',{name:'Clear filters'}).first().click()
  // The name of an agent does not say who made it.
  await expect(page.locator('.rsRow',{hasText:'Persistent agent'}).filter({hasText:'Codex'}).locator('[data-brand]')).toHaveCount(0)
  await open('Helper')
  await expect(sheet.locator('.between [data-brand=devin]')).toBeVisible()
  expect(errors).toEqual([])
})

test('a model kept in a folder goes by its name, and its details still tell where it is',async({page})=>{
  const kept='/home/someone/hub/models--lab--small--4bit/snapshots/0f1e2d3c'
  const {errors,spot,sheet,open}=await boot(page,s=>{
    fleet(s)
    const local={...s.workers.cli,billing:'local' as const,model:kept}
    s.workers={kept:local,file:{...local,model:'C:\\models\\tiny.gguf'},third:{...local,model:'lab/large'}}
  })
  for(const name of [/^small--4bit, /,/^tiny\.gguf, /,/^lab\/large, /])await expect(spot(name)).toBeVisible()
  await visit(page,'Resources')
  await open('kept')
  await expect(sheet.getByText('small--4bit',{exact:true})).toHaveAttribute('title',kept)
  expect(errors).toEqual([])
})

test('a local server has its own mark on the map, and one that nobody knows has a cube',async({page})=>{
  const {errors,spot}=await boot(page,s=>{
    fleet(s)
    const local={...s.workers.cli,billing:'local' as const,kind:'local_api' as const,model:'qwen4:35b'}
    s.workers={ollama:{...local,provider:'ollama'},other:{...local,provider:null,model:'some-model'}}
  })
  await expect(spot(/^Ollama, /).locator('[data-brand=ollama]')).toBeVisible()
  await expect(spot(/^Local server, /).locator('svg.lucide-box')).toBeVisible()
  expect(errors).toEqual([])
})

test('sixty agents fit one map with one tab stop, arrow keys and a filter',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  const {errors,map,spot}=await boot(page,s=>{
    fleet(s)
    const base=s.workers.cli
    s.workers=Object.fromEntries(Array.from({length:60},(_,i)=>['codex-'+i,{...base,provider:'codex',model:'gpt-'+i%7,
      peer:i%5?'box-'+i%5:null,blocked:i===7?'quota exhausted in group shared':null,signed_out:i===8,off:i===9}]))
    s.workers.solo={...base,provider:'claude',peer:'box-1',blocked:'no free slots in shared'}
  })
  await expect(page.getByText(/61 agents on 5 computers/)).toBeVisible()
  await expect(map.locator('[data-spot]')).toHaveCount(5+6+7)
  await expect(map.locator('[data-spot][tabindex="0"]')).toHaveCount(1)
  await map.locator('[data-spot="0"]').focus()
  await page.keyboard.press('ArrowRight')
  await expect(spot(/^Codex, on This computer/)).toBeFocused()
  await page.keyboard.press('ArrowRight')
  await expect(spot(/^gpt-0/)).toBeFocused()
  await page.keyboard.press('ArrowDown')
  await expect(spot(/^gpt-/).nth(1)).toBeFocused()
  await spot(/^box-1/).click()
  await expect(page.getByRole('status').filter({hasText:'shown'})).toContainText('14 of')
  await page.getByRole('button',{name:'Clear filters'}).click()
  const group=page.getByRole('region',{name:'OpenAI'})
  await expect(group.locator('.rsRow')).toHaveCount(24)
  await group.getByRole('button',{name:'Show 37 more'}).click()
  await expect(group.locator('.rsRow')).toHaveCount(61)
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('fleet map retains its focused node when a refreshed fleet inserts an earlier host',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  await page.clock.install()
  const {errors,map,spot,snapshot}=await boot(page,s=>{
    fleet(s)
    const base=s.workers.cli
    s.workers=Object.fromEntries(Array.from({length:60},(_,i)=>['codex-'+i,{...base,provider:'codex',model:'gpt-'+i%7,
      peer:i%5?'box-'+i%5:null}]))
  })
  const host=spot(/^box-3,/),tool=spot(/^Codex, on box-3,/)
  await host.focus()
  const old=await host.getAttribute('data-spot')
  await expect(host).toHaveAttribute('tabindex','0')
  // A new worker on an earlier-sorted host shifts every following map index.
  snapshot.workers.earlier={...snapshot.workers['codex-1'],peer:'box-0'}
  snapshot.as_of=Math.floor(await page.evaluate(()=>Date.now())/1000)
  await page.clock.fastForward(6000)
  await expect(spot(/^box-0,/)).toBeVisible()
  await expect(host).not.toHaveAttribute('data-spot',old!)
  await expect(host).toBeFocused()
  await expect(host).toHaveAttribute('tabindex','0')
  await expect(map.locator('[data-spot][tabindex="0"]')).toHaveCount(1)
  await page.keyboard.press('ArrowRight')
  await expect(tool).toBeFocused()
  await expect(tool).toHaveAttribute('tabindex','0')
  const central=map.getByRole('button',{name:/^Spool, .*Open the queue/})
  await central.focus()
  await page.keyboard.press('ArrowLeft')
  await expect(central).toBeFocused()
  await expect(tool).toHaveAttribute('tabindex','0')
  expect(errors).toEqual([])
})

test('in a large fleet a tool has one card that says where it runs and how many need a look',async({page})=>{
  const {errors,map,spot}=await boot(page,s=>{
    fleet(s)
    const base=s.workers.cli,tools=['codex','claude','devin','grok']
    s.workers=Object.fromEntries(Array.from({length:60},(_,i)=>[tools[i%4]+'-'+i,{...base,provider:tools[i%4],model:'model-'+i%6,
      peer:i%5?'box-'+i%5:null,signed_out:i===4,blocked:i===8?'quota exhausted in group shared':null}]))
    s.queue.jobs=['first','second'].map(id=>({id,run:id,priority:0,status:'running',action:'claude-1',writer:'claude-1',handoffs:0,units:1,
      submitted_ns:0,updated_at:s.as_of-60,pending:true,binding:null,candidate_sha256:null,evidence_recorded:false,learned:false,reason:null,
      pool_sha256:s.pool_sha256,calling:{workers:['claude-1'],role:'writer',step:1,at:s.as_of-60}}))
  })
  await expect(map.locator('[data-spot]')).toHaveCount(5+4+6)
  const codex=spot(/^Codex, on 5 computers/)
  await expect(codex).toHaveAccessibleName('Codex, on 5 computers, 13 of 15 ready, 1 limited, 1 needs sign-in')
  await expect(codex.locator('em.warn')).toHaveText('2')
  await expect(spot(/^Claude Code/)).toHaveAccessibleName('Claude Code, on 5 computers, 2 jobs, 1 of 15 working')
  // A narrow map has room for one number. The state is never cut, and the title says all of it.
  await expect(codex.locator('small em')).toHaveText('13 ready')
  await expect(codex).toHaveAttribute('title','Codex, 13 of 15 ready, 1 limited, 1 needs sign-in')
  expect(await map.locator('small em').evaluateAll(list=>list.filter(e=>e.getBoundingClientRect().right>e.parentElement!.getBoundingClientRect().right+.5).length)).toBe(0)
  // All of it fits on a screen, and no two cards of a column touch.
  await expect(page.getByRole('button',{name:'Show the whole map'})).toHaveCount(0)
  const cards=await map.locator('[data-spot]').evaluateAll(list=>list.map(e=>e.getBoundingClientRect()).map(r=>({column:r.left,top:r.top,end:r.bottom})))
  for(const [i,card] of cards.entries())if(cards[i-1]?.column===card.column)expect(card.top).toBeGreaterThan(cards[i-1].end)
  await codex.click()
  await expect(page.getByRole('searchbox',{name:'Filter accounts'})).toHaveValue('"Codex"')
  // The agents, a Codex tool on another computer and an agent of that name.
  await expect(page.getByRole('status').filter({hasText:'shown'})).toContainText('17 of')
  await page.getByRole('searchbox',{name:'Filter accounts'}).fill('claude-1')
  await expect(page.locator('.rsRow').first()).toContainText('Working2 jobs')
  expect(errors).toEqual([])
})

test('an unreviewed factory never looks for tools, keys or agents',async({page})=>{
  const {calls,errors}=await boot(page,fleet,false)
  await visit(page,'Everything')
  await expect(page.getByText(/Review this pool to see the tools/)).toBeVisible()
  await expect(page.locator('.rsRow')).toHaveCount(5)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})


test('a cached computer reading ages on the map and a failed read never appears current',async({page})=>{
  await page.clock.install()
  let mode:'healthy'|'future'|'failed'|'error'='healthy',at:number|undefined,reads=0
  const sample=(now:number):ComputeSample=>({
    version:1,platform:'macos',observed_at:now,sample_ms:1000,cpu_threads:12,cpu_busy_bps:0,load_1m:0,
    ram_total_bytes:16*2**30,ram_available_bytes:8*2**30,compressed_bytes:null,disk_available_bytes:4*2**30,
    disk_free_bytes:3*2**30,disk_total_bytes:100*2**30,swap_total_bytes:0,swap_used_bytes:0,
    swap_in_bytes_per_sec:null,swap_out_bytes_per_sec:null,commit_limit_bytes:null,commit_used_bytes:null,
    memory_pressure:'normal',pressure:'normal',model:'Fixture workstation',processor:'Fixture processor',
  })
  const {map,errors}=await boot(page,s=>{fleet(s);s.workers.peer={...s.workers.cli,peer:'Studio',remote:true}},true,[],(now,hash)=>{
    reads++
    if(mode==='error')throw Error('Synthetic poll failure')
    const observed=(at??now)+(mode==='future'?120:0),measured=sample(observed)
    return {version:1,as_of:observed,pool_sha256:hash,machines:{
      local:{sample:measured,scan_failed:mode==='failed',fresh:true,workers:['cli','devin'],trend:[]},
    }}
  })
  const host=map.getByRole('button',{name:/^This computer,/}),studio=map.getByRole('button',{name:/^Studio,/}),tip=page.getByRole('tooltip')
  const labels={
    old:['Last reading','The last machine reading is historical.'],
    future:['Clock ahead','Observation time is ahead of this clock.'],
    failed:['Check failed','The last machine check failed. Values are not current.'],
    error:['Read failed','The latest reading could not be loaded. Values are not current.'],
  } as const
  const shows=async(state:'healthy'|keyof typeof labels)=>{
    // The tip moves title to data-title while its trigger is active.
    await studio.hover()
    if(state==='healthy')await expect(host).toHaveAttribute('data-os','apple')
    else{
      await expect(host).not.toHaveAttribute('data-os','apple')
      await expect(host).toHaveAccessibleName(new RegExp(labels[state][0],'i'))
      await expect(host).toContainText(labels[state][0])
      await expect(host).toHaveAttribute('title',new RegExp(labels[state][1]))
    }
    // Reopen the tip after the data changes.
    await host.hover()
    if(state==='healthy'){
      await expect(tip).toContainText('Fixture processor')
      await expect(tip).toContainText(/of disk left.*Load 0\.00/)
    }else{
      await expect(tip).toContainText(labels[state][1])
      await expect(tip).not.toContainText(/of disk left|Load 0\.00|Fixture processor/)
    }
  }
  await expect(host).toHaveAccessibleName(/Fixture workstation/)
  await expect(studio).toHaveAccessibleName(/not read/)
  await studio.hover()
  await expect(tip).toContainText('This computer was not read.')
  await shows('healthy')
  // A cached fresh flag alone is no longer enough. The sample stays unchanged.
  await page.clock.fastForward(50_000)
  await shows('old')
  await host.focus()
  await page.keyboard.press('ArrowRight')
  await expect(host).not.toBeFocused()
  await expect(map.locator('[data-spot]:focus')).toHaveCount(1)
  for(const next of ['future','failed','healthy','error'] as const){
    mode=next
    at=await page.evaluate(()=>Math.floor(Date.now()/1000))
    const before=reads
    await page.clock.fastForward(15_001)
    await expect.poll(()=>reads).toBeGreaterThan(before)
    await shows(next)
  }
  expect(errors).toEqual([])
})


test('worker details distinguish configured slots, reserved places and effective capacity without inferring execution location',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  await page.clock.install()
  const {calls,sheet,open,close}=await boot(page,s=>{
    fleet(s)
    s.groups.shared.slots=4
    s.groups.shared.active=3
    s.workers.devin={...s.workers.devin,slot_limit:5,funding:{...s.workers.devin.funding,free_slots:2,funded:7}}
    s.workers.serverless={...s.workers.devin,target:{kind:'serverless',provider:'example'},observation:null}
    // Nobody set a limit here. The engine counts down from the largest number that it can hold.
    const funding={...s.workers.devin.funding,funded:4294967294}
    s.workers.computer={...s.workers.devin,funding,target:{kind:'computer',provider:'example'},observation:null}
  })
  await visit(page,'Everything')
  for(const [name,kind,times] of [['Devin','VM','7'],['serverless','serverless','7'],['computer','computer use','No limit']]){
    await open(name)
    await expect(sheet).toContainText('Subscription · configured '+kind+' target')
    await expect(sheet).toContainText('Launch hostThis computer')
    await expect(sheet).toContainText('Configured group slots4')
    await expect(sheet).toContainText('Reserved group places3')
    await expect(sheet).toContainText('Effective group places2 of 5 free')
    await expect(sheet).toContainText('Estimated funded calls'+times)
    await expect(sheet).toContainText('not observed provider sessions')
    await expect(sheet).toContainText('not a provider concurrency entitlement')
    await close()
  }
  await open('Devin')
  await page.clock.fastForward(31_000)
  await expect(sheet).toContainText('Current places and funding unknown.')
  await expect(sheet).toContainText('Reserved group placesUnknown')
  await expect(sheet).toContainText('Effective group placesUnknown')
  await expect(sheet).toContainText('Estimated funded callsUnknown')
  expect(calls.filter(r=>['work','refresh','queue','updateItself'].includes(r.op))).toEqual([])
})

test('fleet map separates declared targets from measured hosts and only current modeled activity moves',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  await page.clock.install()
  const {map,spot}=await boot(page,s=>{
    fleet(s)
    s.workers.serverless={...s.workers.cli,target:{kind:'serverless',provider:'example'},observation:null}
    s.workers.computer={...s.workers.cli,target:{kind:'computer',provider:'example'},observation:{state:'available',evidence:'worker_ready',checked_at:s.as_of+1}}
    s.workers.reviewer.observation=null
    s.queue.away=[{id:'real-cloud',run:'real-cloud',status:'running',writer:'reviewer',updated_at:s.as_of,calling:{workers:['reviewer'],role:'writer',step:1,at:s.as_of-5},away:{number:14,title:'Cloud work',status:'A session works on it.'}} as unknown as Snapshot['queue']['jobs'][number]]
    s.queue.jobs=[{id:'unconfirmed',run:'unconfirmed',status:'running',writer:'serverless',pool_sha256:s.pool_sha256,calling:{workers:['serverless'],role:'writer',step:1,at:s.as_of},updated_at:s.as_of} as unknown as Snapshot['queue']['jobs'][number]]
    // A job keeps its last writer while checks run between calls.
    s.queue.jobs.push({...s.queue.jobs[0],id:'checks',run:'checks',writer:'cli',calling:undefined})
  })
  const vm=spot(/^Cloud execution target, Devin VM · T4,/),hosted=spot(/^Cloud execution target, Example hosted session,/),serverless=spot(/^Cloud execution target, Example serverless,/),computer=spot(/^Computer use target, Example computer use,/)
  await expect(vm).toHaveAccessibleName(/Target matched/)
  await expect(hosted).toHaveAccessibleName(/Reported session/)
  await expect(serverless).toHaveAccessibleName(/Target unconfirmed/)
  await expect(computer).toHaveAccessibleName(/Target unconfirmed/)
  await expect(map.locator('[data-target]')).toHaveCount(4)
  for(const target of [vm,hosted,serverless,computer])await expect(target).not.toHaveAttribute('data-os',/.+/)
  await expect(map.locator('svg g .tpLive')).toHaveCount(1)
  await expect(page.getByText('On a call now',{exact:true})).toHaveCount(0)
  const writer=spot(/^cli, on This computer,/)
  await expect(writer).toHaveAccessibleName(/Running checks/)
  await expect(writer).toContainText('Running checks')
  await expect(spot(/^This computer, 1 agent/)).toBeVisible()
  await expect(spot(/^Studio,/)).toHaveCount(0)
  await hosted.focus();await page.keyboard.press('ArrowRight')
  await expect(spot(/^Example hosted session, launch host Studio/)).toBeFocused()
  await page.clock.fastForward(31_000)
  await expect(vm).toHaveAccessibleName(/Target unconfirmed/)
  await expect(hosted).toHaveAccessibleName(/Target unconfirmed/)
  await expect(map.locator('svg g .tpLive')).toHaveCount(0)
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
})

test('fleet map keeps distinct declared accelerator routes apart without claiming GPU allocation',async({page})=>{
  await page.setViewportSize({width:840,height:650})
  await page.clock.install()
  const {map,spot}=await boot(page,s=>{
    fleet(s)
    s.workers['devin-g4']={...s.workers.devin,target:{kind:'vm',provider:'devin',accelerator:'G4'},capabilities:['G4'],observation:null}
  })
  await expect(map.locator('[data-target="vm"]')).toHaveCount(2)
  const t4=spot(/^Cloud execution target, Devin VM · T4,/),g4=spot(/^Cloud execution target, Devin VM · G4,/)
  await expect(t4).toHaveAccessibleName(/Target matched/)
  await expect(g4).toHaveAccessibleName(/Target unconfirmed/)
  await expect(g4).not.toHaveAttribute('data-os',/.+/)
  await g4.click()
  await expect(page.getByRole('searchbox',{name:'Filter accounts'})).toHaveValue('"Devin VM · G4"')
  await expect(page.locator('.rsRow')).toHaveCount(1)
})

test('models that differ at the end stay distinct on a narrow map and longer names still have a tip',async({page})=>{
  await page.setViewportSize({width:320,height:877})
  const names=['fixture-model-large-35b','fixture-model-large-70b'],long='fixture-model-with-a-name-that-takes-more-than-two-lines'
  const {map,errors}=await boot(page,s=>{
    fleet(s)
    const local={...s.workers.cli,billing:'local' as const,kind:'local_api' as const,provider:'ollama'}
    s.workers=Object.fromEntries([...names,long].map((model,i)=>['local-'+i,{...local,model}]))
  })
  for(const name of names){
    const label=map.getByText(name,{exact:true})
    await expect(label).toBeVisible()
    await expect.poll(()=>label.evaluate(e=>Math.max(e.scrollWidth-e.clientWidth,e.scrollHeight-e.clientHeight))).toBeLessThanOrEqual(1)
  }
  await map.getByText(long,{exact:true}).hover()
  await expect(page.getByRole('tooltip')).toContainText(long)
  expect(errors).toEqual([])
})

test('a fleet card keeps the tool mark and its full reset time in both narrow layouts',async({page})=>{
  await page.setViewportSize({width:320,height:877})
  const {map,spot,errors}=await boot(page,s=>{
    fleet(s)
    s.windows.day={kind:'observed',limit:100,used:100,remaining:0,observed_at:s.as_of,observed_remaining_bps:0,
      reset_at:s.as_of+900,expires_at:null,valid_until:s.as_of+900,expired:false,error:null}
    s.workers.codex={...s.workers.cli,model:'example',windows:['day'],blocked:'quota exhausted in window day'}
  })
  const tool=spot(/^Codex, on This computer, Limited until /),detail=tool.locator('small')
  const status=await detail.innerText()
  expect(status).toMatch(/^Limited until \d+:\d\d/)
  const columns=()=>map.locator('[data-spot]').evaluateAll(nodes=>new Set(nodes.map(n=>n.getBoundingClientRect().left)).size)
  // The map stacks its columns at 320, then uses narrow side-by-side cards at 680.
  for(const width of [320,680,1440]){
    await page.setViewportSize({width,height:877})
    await expect.poll(columns).toBe(width===320?1:3)
    await expect(tool.locator('[data-brand="codex"]')).toBeVisible()
    await expect(detail).toHaveText(status)
    await expect(tool).toHaveAccessibleName('Codex, on This computer, '+status)
    await expect.poll(()=>detail.evaluate(e=>Math.max(e.scrollWidth-e.clientWidth,e.scrollHeight-e.clientHeight))).toBeLessThanOrEqual(1)
    // A wrapper with display:contents can have opacity without dimming its text.
    await spot(/^Cloud execution target, Example hosted session,/).focus()
    await expect.poll(()=>tool.evaluate(card=>{
      const opacity=(el:Element):number=>el===card?1:
        (el.getClientRects().length?Number(getComputedStyle(el).opacity):1)*opacity(el.parentElement!)
      const mark=opacity(card.firstElementChild!)
      return mark<1&&opacity(card.querySelector('b')!)===mark&&opacity(card.querySelector('small')!)===mark
    })).toBe(true)
    await tool.focus()
  }
  expect(errors).toEqual([])
})

test('fleet threads and their nodes fit the smallest text-size viewport without sideways scrolling',async({page})=>{
  await page.setViewportSize({width:585,height:877})
  const {map,spot,errors}=await boot(page,s=>{
    fleet(s)
    s.workers.devin.model='swe-2.1'
  })
  const scroller=page.locator('.tpScroll').first()
  await expect(map).toBeVisible()
  const picture=process.env.SPOOL_PICTURES
  if(picture)for(const theme of ['light','dark']){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await page.locator('.tpMap').first().screenshot({path:`${picture}/fleet-fit-585-${theme}.png`})
  }
  await expect.poll(()=>scroller.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  const boxes=()=>map.locator('[data-spot]').evaluateAll(list=>list.map(e=>{
    const r=e.getBoundingClientRect(),parent=e.closest('.tpScroll')!.getBoundingClientRect()
    return {left:r.left-parent.left,right:r.right-parent.right,top:r.top,bottom:r.bottom}
  }))
  const cards=await boxes()
  for(const [i,b] of cards.entries()){
    expect(b.left).toBeGreaterThanOrEqual(0)
    expect(b.right).toBeLessThanOrEqual(0)
    if(i)expect(b.top).toBeGreaterThan(cards[i-1].bottom)
  }
  const host=spot(/^This computer, 1 agent/),tool=spot(/^cli, on This computer,/)
  await host.focus()
  await host.press('ArrowRight')
  await expect(tool).toBeFocused()
  const model=map.getByRole('button',{name:/^swe-2.1,/i})
  await expect(model).toBeVisible()
  await page.setViewportSize({width:1440,height:930})
  await expect.poll(async()=>new Set((await boxes()).map(b=>b.left)).size).toBe(3)
  await expect(tool).toBeFocused()
  await page.setViewportSize({width:585,height:877})
  await expect.poll(async()=>new Set((await boxes()).map(b=>b.left)).size).toBe(1)
  await expect(tool).toBeFocused()
  expect(errors).toEqual([])
})
