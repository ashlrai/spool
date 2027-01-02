import { type Locator, type Page } from '@playwright/test'
import { test as base, expect, soon, visit } from './app'
import type { Activity, Job, Maintenance, News, Operation, Snapshot, Workspace } from '../src/types'
import type { ComputeSample } from '../src/Compute'
import type { Renewal } from '../src/Renewal'

// Drive the shipped views at the Tauri boundary. No underlying command,
// credential, provider, installation or real filesystem is accessible here.
const pool='1'.repeat(64),approval='2'.repeat(64),gb=1024**3
const button=(page:Page|Locator,name:string)=>page.getByRole('button',{name,exact:true})
// With SPOOL_TEST_SHOTS set, keep a picture of the state for review.
const shot=async(page:Page,name:string)=>{
  const dir=process.env.SPOOL_TEST_SHOTS
  if(dir)await page.screenshot({path:`${dir}/${name}.png`,fullPage:true})
}

function factory(){
  const now=Math.floor(Date.now()/1000)
  const workspace:Workspace={name:'Workshop',file:'/example/pool.json',token:'e'.repeat(64),
    access:{trusted:true,allIn:true,autoRefresh:false,monitorCompute:false}}
  const grant={free_slots:1,funded:1,paused:false,spend_by:null,next_hour:null,limiting_windows:[],limiting_groups:[]}
  const snapshot:Snapshot={pool_sha256:pool,as_of:now,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    groups:{openai:{active:0,slots:1,used:2,limit:10,billing:'subscription',windows:[],expires_at:null,paused_until:null}},
    workers:{codex:{group:'openai',billing:'subscription',remote:false,windows:[],state:'eligible',peer:null,blocked:null,probe:true,
      model:'gpt-example-1',capabilities:['code'],context_bytes:8192,slot_limit:1,units:1,observation:null,funding:grant}},
    actions:{solo:{writer:'codex',readers:[]}},eligible_actions:{solo:grant},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]}}
  const header={version:1,pool_sha256:pool,as_of:now}
  const inventory=(current:string)=>({version:1,observed_at:now,platform:'macos',tools:{
    codex:{manager:'npm',current,available:'1.2.4',state:current==='1.2.4'?'current':'available',detail:'newer_release',observed_at:now},
    gemini:{manager:'none',current:null,available:null,state:'missing',detail:'not_found',observed_at:now}}})
  const spool:Renewal={answer:'Everything is current. Checked 5m ago.',on:true,version:'0.1.0',latest:'0.1.0',notes:['Jobs start twice as fast'],
    ready:null,works:false,asks:false,agreed:false,failed:null,registered:false,computers:[{id:'local',has:'App 0.1.0, command line 0.1.0',waits:null},
      {id:'studio',has:'Worker 0.1.0',waits:null}]}
  const tools=['codex','gemini']
  const machines={local:inventory('1.2.3'),studio:inventory('1.2.4')}
  const policy:Maintenance={integrations:false,cleanup:false,tools:['codex'],fleet:false,
    intervalHours:6,spoolCli:false,spoolDesktop:false,source:false}
  const sample=(offset:number):ComputeSample=>({version:1,platform:'macos',observed_at:now-offset,sample_ms:250,cpu_threads:8,
    cpu_busy_bps:offset?1200:4100,load_1m:2.5,ram_available_bytes:9*gb,ram_total_bytes:16*gb,compressed_bytes:gb,
    swap_total_bytes:2*gb,swap_used_bytes:0,swap_in_bytes_per_sec:0,swap_out_bytes_per_sec:0,commit_limit_bytes:null,
    commit_used_bytes:null,disk_free_bytes:9*gb,disk_available_bytes:(offset?31:29)*gb,disk_total_bytes:128*gb,disk_pressure:'normal',
    memory_pressure:'normal',pressure:'normal'})
  const machine={sample:sample(0),workers:['codex'],fresh:true,scan_failed:false,trend:[sample(20),sample(0)],idle_models:[] as string[],
    disk_forecast:{bytes_per_hour:7*gb,full_at:now+4*3600}}
  const kept=(freed=0)=>({leftovers:false,since:now-7200,grew:{checks:3*gb,work:-gb},look:{version:1,observed_at:now,complete:true,busy:false,
    refused:{'~/old':'is not there'},kinds:{checks:{items:9,bytes:23*gb,removable:20*gb,freed},caches:{items:0,bytes:0,removable:0,freed:0},
      work:{items:2,bytes:gb,removable:gb,freed:0},leftovers:{items:80,bytes:210*gb,removable:36*gb,freed:0}}}})
  const resting={memory_bytes:null,used_at:null,used_by:[] as string[]}
  const ofOwn=[{...resting,name:'qwen:35b',keeper:'Ollama',bytes:34*gb,memory_bytes:21*gb,used_at:now-7200,used_by:['qwen'],removal:'ollama rm qwen:35b'},
    {...resting,name:'maker/coder-30b-instruct-4bit',keeper:'Hugging Face',bytes:15*gb,removal:'hf cache rm model/maker/coder-30b-instruct-4bit'},
    {...resting,name:'Earlier prompts',keeper:'oMLX',bytes:16*gb,removal:'delete the SSD cache in the dashboard of oMLX'}]
  const here=kept()
  // Only this computer has the jobs and runs of the factory.
  Object.assign(here.look.kinds,{kept:{items:19_754,bytes:1.5*gb,removable:0,freed:0}})
  const stores={local:{...here,models:ofOwn},studio:kept(),offline:{leftovers:false,look:null}}
  const compute={...header,machines:{local:machine,studio:{...machine,sample:sample(130),trend:[sample(130)],workers:[],fresh:false}} as Record<string,object>,
    spool:{cores_in_use:5,cores_allowed:6,cores_left:2,work_waits:true}}
  const calls:Operation[]=[]
  const state={workspace,snapshot,spool,compute,calls,tools,machines,policy:policy as Maintenance|null,maintenanceBusy:false,lost:false,readLost:false,last:null as unknown,
    halfDone:false,gone:false,foreign:'',answer:Promise.resolve() as Promise<unknown>,upkeepReply:Promise.resolve(),
    policyHash:approval,upkeepAt:now,upkeepLost:false,
    news:{checked_at:0,unread:0,findings:[],sources:[]} as News}
  function invoke(req:Operation){
    calls.push(req)
    switch(req.op){
      case 'bootstrap':
        if(state.foreign)throw Error(state.foreign)
        return state.gone?null:workspace
      case 'choose':return workspace
      case 'catalog':return {open:0,covered:0,challenges:[]}
      case 'outside':return {on:false,sessions:[]}
      case 'menuBar':return true
      case 'companion':return false
      case 'history':return {turns:[],unreadable:0}
      case 'activity':return {as_of:snapshot.as_of,since:snapshot.as_of-req.minutes*60,runs:[],unreadable:0,truncated:false,hands_stopped:false} satisfies Activity
      case 'snapshot':
        if(state.lost&&req.refresh)throw Error('Connection lost')
        if(state.readLost&&!req.refresh)throw Error('Private synthetic read failure')
        return snapshot
      case 'models':return {...header,offered:[],work:[]}
      case 'upkeep':{
        const p=state.policy
        const report={...header,as_of:state.upkeepAt,spool:state.spool,tools,machines,source_supported:true,maintaining:state.maintenanceBusy,
          authorized:!!p&&workspace.maintenance===state.policyHash,policy_sha256:p?state.policyHash:null,last:state.last,next_at:p?0:null,
          policy:p&&{version:1,pool_sha256:pool,hosts:p.fleet?['local','studio']:['local'],tools:p.tools,
            integrations:p.integrations,cleanup:p.cleanup,news:p.news,news_readers:p.newsReaders,spool_cli:p.spoolCli,
            spool_desktop:p.spoolDesktop,source:p.source,interval_hours:p.intervalHours},
          checked:req.refresh?{...header,machines}:undefined}
        return state.upkeepReply.then(()=>{
          if(state.upkeepLost)throw Error('Synthetic read failure')
          return report
        })
      }
      case 'updateItself':return state.spool=req.on===undefined?{...state.spool,asks:false,agreed:true,ready:state.spool.latest}:{...state.spool,on:req.on,answer:req.on?'Everything is current. Checked 1s ago.':'Spool does not update itself. You turned that off.'}
      case 'restart':
        if(state.halfDone)throw Error('Spool restarts once it has done what it is doing')
        return null
      case 'resumed':return null
      case 'lead':return state.answer
      case 'news':return state.news
      case 'describe':return {family:'repair',goal:'Return 0 for an empty list.',files:['mean.py'],writable:['mean.py'],resources:null,attempts:3,budget:3,guards:0}
      case 'notes':return {notes:[]}
      case 'newsCheck':return state.news={...state.news,checked_at:now,unread:3,sources:[
        {id:'codex',name:'Codex',used:true,url:'https://learn.chatgpt.com/docs/changelog',read_at:now,failing:false,unread:2,latest:{title:'Codex CLI Release: 0.179.0',at:now-86400*4,url:'https://learn.chatgpt.com/docs/changelog'}},
        {id:'claude-code',name:'Claude Code',used:true,url:'https://code.claude.com/docs/en/changelog',read_at:now,failing:false,unread:1,latest:{title:'2.1.354',at:null,url:'https://code.claude.com/docs/en/changelog'}},
        {id:'ollama',name:'Ollama',used:true,url:'https://github.com/ollama/ollama/releases',read_at:now-86400,failing:true,unread:0,latest:null}]}
      case 'newsRead':return state.news={...state.news,status:'read',unread:0,read:{entries:3,found:3,by:'codex',units:1},findings:[
        {id:'aaaaaaaaaaaa',source:'codex',name:'Codex',title:'Codex CLI Release: 0.179.0',at:now-86400*4,url:'https://learn.chatgpt.com/docs/changelog',kind:'breaking',
          summary:'The example flag is retired next month.',advice:'Move the Codex worker to `--new-flag` before then.',spool:true,by:'codex',found_at:now},
        {id:'bbbbbbbbbbbb',source:'claude-code',name:'Claude Code',title:'2.1.354',at:null,url:'https://code.claude.com/docs/en/changelog',kind:'feature',
          summary:'Print mode can report when each limit resets.',advice:'Read resets from it, so work lands before a limit expires.',spool:false,by:'codex',found_at:now},
        {id:'cccccccccccc',source:'claude-code',name:'Claude Code',title:'2.1.354',at:null,url:'https://code.claude.com/docs/en/changelog',kind:'breaking',
          summary:'An interactive editor command is retired.',advice:'The provider notes a change to its own interface.',spool:false,by:'codex',found_at:now}]}
      case 'newsDismiss':return state.news={...state.news,read:undefined,findings:state.news.findings.filter(f=>f.id!==req.id)}
      case 'maintenance':
        state.policy=req.policy
        workspace.maintenance=req.policy?approval:null
        return workspace
      case 'maintain':return {version:1,status:'deferred',reason:'busy'}
      case 'compute':{
        const allowed=req.cores||6
        if(req.cores!==undefined)compute.spool={cores_in_use:0,cores_allowed:allowed,cores_left:8-allowed,work_waits:false}
        return compute
      }
      case 'work':
        Object.assign(snapshot.queue,{consumer_active:true,kept:req.keep?{error:null}:null})
        return {}
      case 'control':
        Object.assign(snapshot.queue,{consumer_active:false,kept:null})
        return {}
      case 'topology':return {...header,nodes:[],edges:[]}
      case 'keys':return {keys:[],accounts:[]}
      case 'tell':return {about:'everything',quiet:null,app:false,mac:'none'}
      case 'storage':
        if(state.lost&&req.free)throw Error('Connection lost')
        return {...header,machines:req.free?{[req.host!]:kept(20*gb)}:stores}
      case 'trace':return []
      default:throw Error('Unexpected operation '+req.op)
    }
  }
  return {invoke,state}
}

type Frame={token:string;request:Operation}
const test=base.extend<{fixture:ReturnType<typeof factory>['state']}>({
  fixture:async({page,baseURL},use)=>{
    const {state,invoke}=factory()
    const violations:string[]=[]
    page.on('pageerror',err=>violations.push(err.message))
    await page.route(/^https?:\/\//,route=>{
      const origin=new URL(route.request().url()).origin
      if(origin===new URL(baseURL!).origin)return route.fallback()
      violations.push(origin)
      return route.abort()
    })
    await page.exposeFunction('fixtureDispatch',({token,request}:Frame)=>{
      // Spool itself needs no factory, so it takes any token.
      if(request.op!=='updateItself'&&token!==(['bootstrap','catalog','choose','restart','resumed'].includes(request.op)?'':state.workspace.token))violations.push('Wrong workspace')
      try{return invoke(request)}catch(e){
        if(!state.lost&&!state.halfDone&&!state.foreign&&!(state.readLost&&request.op==='snapshot'&&!request.refresh))violations.push(String(e))
        throw e
      }
    })
    await page.addInitScript(()=>{
      const bridge=window as unknown as {fixtureDispatch:(frame:Frame)=>Promise<unknown>}
      Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:Frame)=>{
        if(command!=='dispatch')throw Error('Unexpected command')
        return bridge.fixtureDispatch(frame)
      }}})
    })
    await use(state)
    expect(violations).toEqual([])
  }
})

test('without all-in, upkeep stays on this computer',async({page,fixture})=>{
  fixture.workspace.access.allIn=false
  fixture.snapshot.all_in=false
  await page.goto('/')
  await visit(page,'Updates')
  await button(page,'Review scope').click()
  await expect(page.getByRole('checkbox',{name:/Include connected/})).toBeDisabled()
  expect(fixture.calls.some(c=>c.op==='maintain'||c.op==='maintenance')).toBe(false)
})

function onlyStatus(calls:Operation[],reads:number){
  expect(calls.filter(c=>['upkeep','maintain','maintenance','restart','updateItself','work'].includes(c.op)))
    .toEqual(Array(reads).fill({op:'upkeep',refresh:false}))
}

test('maintenance review explains device approval without assuming the scope changed',async({page,fixture})=>{
  await stood(page,{page:'updates'})
  await page.goto('/')
  const box=page.getByLabel('Automatic maintenance')
  await expect(box).toContainText('This device has no matching approval. The scope may be unchanged.')
  await button(box,'Review scope').click()
  await expect(box.getByRole('checkbox',{name:'Codex CLI'})).toBeChecked()
  await button(box,'Cancel').click()
  await expect(button(box,'Run maintenance')).toHaveCount(0)
  onlyStatus(fixture.calls,1)
})

test('maintenance review distinguishes a different policy with the same tool count',async({page,fixture})=>{
  fixture.workspace.maintenance=approval
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Updates')
  const box=page.getByLabel('Automatic maintenance')
  await expect(box).toContainText('Approved on this device')
  fixture.policy!.tools=['gemini']
  fixture.policyHash='3'.repeat(64)
  await page.clock.fastForward(20_000)
  await expect(box).toContainText('The saved policy differs from the one approved on this device.')
  await expect(button(box,'Run maintenance')).toHaveCount(0)
  await button(box,'Review scope').click()
  await expect(box.getByRole('checkbox',{name:'Gemini CLI'})).toBeChecked()
  await expect(box.getByRole('checkbox',{name:'Codex CLI'})).not.toBeChecked()
  onlyStatus(fixture.calls,2)
})

test('maintenance status can be read again after a failed poll during a run',async({page,fixture})=>{
  fixture.workspace.maintenance=approval
  fixture.maintenanceBusy=true
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Updates')
  const box=page.getByLabel('Automatic maintenance')
  await expect(box.getByText('Running',{exact:true})).toBeVisible()
  fixture.upkeepLost=true
  await page.clock.fastForward(20_000)
  await expect(page.getByRole('alert')).toBeVisible()
  const retry=button(page,'Retry')
  await expect(retry).toBeEnabled()
  await expect(box).toContainText('Status unavailable')
  await expect(page.getByRole('table')).not.toContainText('Approved')
  fixture.maintenanceBusy=fixture.upkeepLost=false
  await retry.click()
  await expect(box).toContainText('Approved on this device')
  await expect(button(box,'Run maintenance')).toBeEnabled()
  onlyStatus(fixture.calls,3)
})

test('a stale maintenance reading cannot request review',async({page,fixture})=>{
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Updates')
  const box=page.getByLabel('Automatic maintenance')
  await expect(button(box,'Review scope')).toBeEnabled()
  await page.clock.fastForward(31_000)
  await expect(box).toContainText('Status unavailable')
  await expect(box).not.toContainText('Review required')
  await expect(button(box,'Review scope')).toHaveCount(0)
  fixture.upkeepAt=Math.floor(await page.evaluate(()=>Date.now())/1000)
  await button(page,'Retry').click()
  await expect(button(box,'Review scope')).toBeEnabled()
  onlyStatus(fixture.calls,3)
})

test('an incomplete maintenance reading gives no reason to approve or run',async({page,fixture})=>{
  fixture.policyHash=''
  await page.goto('/')
  await visit(page,'Updates')
  await expect(page.getByRole('alert')).toContainText('Could not verify maintenance status')
  await expect(button(page,'Review scope')).toHaveCount(0)
  await expect(button(page,'Run maintenance')).toHaveCount(0)
  fixture.policyHash=approval
  await button(page,'Retry').click()
  await expect(button(page,'Review scope')).toBeEnabled()
  onlyStatus(fixture.calls,2)
})

test('a check that takes a minute is no lost reading',async({page,fixture})=>{
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Updates')
  let done=()=>{}
  await expect(button(page,'Check for updates')).toBeEnabled()
  fixture.upkeepReply=new Promise<void>(resolve=>{done=resolve})
  await button(page,'Check for updates').click()
  await page.clock.fastForward(45_000)
  await expect(button(page,'Checking…')).toBeDisabled()
  // The page has looked at the clock by then.
  await page.waitForTimeout(500)
  await expect(page.getByRole('alert')).toHaveCount(0)
  done()
})

test('a note starts under the name it belongs to',async({page,fixture:_})=>{
  // Where the letters start, not the boxes around them.
  const left=(at:Locator)=>at.evaluate(e=>{
    const words=document.createRange()
    words.selectNode(document.createTreeWalker(e,NodeFilter.SHOW_TEXT).nextNode()!)
    return words.getBoundingClientRect().left
  })
  await page.goto('/')
  await visit(page,'Updates')
  const cell=page.locator('.upTable td').first()
  expect(Math.abs(await left(cell)-await left(cell.locator('small')))).toBeLessThan(1)
})

test('saved policy needs local approval before idle maintenance, and approval can be revoked',async({page,fixture})=>{
  fixture.spool.registered=true
  await page.goto('/')
  await visit(page,'Updates')
  await expect(page.getByText('Review required')).toBeVisible()
  await expect(button(page,'Run maintenance')).toHaveCount(0)
  await button(page,'Check for updates').click()
  await expect(page.getByText(/Update check finished/)).toBeVisible()
  expect(fixture.calls.filter(c=>c.op==='upkeep')).toEqual([{op:'upkeep',refresh:false},{op:'upkeep',refresh:true}])
  const software=page.getByRole('table')
  await expect(software).toContainText('1.2.3')
  await page.getByRole('button',{name:/^studio/}).click()
  await expect(software).toContainText('Up to date')
  await button(page,'Review scope').click()
  await page.getByRole('checkbox',{name:/Include connected/}).check()
  await page.getByRole('checkbox',{name:/Storage cleanup/}).check()
  await page.getByRole('checkbox',{name:/^Changelogs/}).check()
  const reader=page.getByRole('combobox',{name:/Read by/})
  await expect(page.getByText('Uses no calls.')).toBeVisible()
  await reader.selectOption('codex')
  await expect(page.getByText(/One call a pass/)).toBeVisible()
  await page.getByRole('checkbox',{name:/Replace your own builds/}).check()
  await page.getByRole('combobox',{name:/Check when idle/}).selectOption('12')
  await button(page,'Approve maintenance').click()
  await expect(page.getByText('Approved on this device')).toBeVisible()
  expect(fixture.calls.filter(c=>c.op==='maintenance')).toEqual([{op:'maintenance',policy:{
    tools:['codex'],fleet:true,cleanup:true,news:true,newsReaders:['codex'],keepImprove:false,integrations:false,
    source:true,spoolCli:true,spoolDesktop:true,intervalHours:12}}])
  await button(page,'Run maintenance').click()
  await expect(page.getByText('Deferred until the queue has stopped and every agent call has ended.')).toBeVisible()
  expect(fixture.calls.filter(c=>c.op==='maintain')).toEqual([{op:'maintain',ifDue:false}])
  await button(page,'Revoke approval').click()
  await button(page,'Confirm removal').click()
  await expect(button(page,'Set up maintenance')).toBeVisible()
  expect(fixture.calls.filter(c=>c.op==='maintenance').at(-1)).toEqual({op:'maintenance',policy:null})
})

test('the three Grok Build software entries keep their own existing versions and scope',async({page,fixture})=>{
  const tools=fixture.machines.local.tools as Record<string,object>
  const observed_at=fixture.snapshot.as_of
  tools.grok={manager:'native',current:'1.1.1',available:null,state:'current',detail:'',observed_at}
  tools['cursor-cli']={manager:'native',current:'2.2.2',available:null,state:'current',detail:'',observed_at}
  tools.cursor={manager:'app',current:'3.3.3',available:null,state:'current',detail:'',observed_at}
  fixture.tools.push('grok','cursor-cli','cursor')
  fixture.workspace.maintenance=approval
  fixture.policy!.tools.push('cursor-cli')
  await page.goto('/')
  await visit(page,'Updates')
  await page.getByRole('button',{name:/^This computer/}).click()
  const table=page.getByRole('table',{name:'Software on This computer'})
  for(const [name,version,scope] of [
    ['Grok Build TUI','1.1.1','Excluded'],
    ['Grok Build CLI (former Cursor CLI)','2.2.2','Approved'],
    ['Grok Build Desktop (former Cursor)','3.3.3','Excluded'],
  ]) {
    const row=table.getByRole('row').filter({has:page.getByText(name,{exact:true})})
    await expect(row).toHaveCount(1)
    await expect(row).toContainText(version)
    await expect(row).toContainText(scope)
  }
  expect(fixture.calls.filter(c=>c.op==='maintenance'||c.op==='maintain'||c.op==='restart'||c.op==='updateItself')).toEqual([])
})

test('an app that has its update says that it waits for a restart, and since when',async({page,fixture})=>{
  const now=fixture.snapshot.as_of
  const row={manager:'app',current:'1.14.0',available:'1.15.0',observed_at:now},day=86400
  const tools=fixture.machines.local.tools as Record<string,object>
  tools['grok-bot']={...row,state:'available',detail:'restart_to_update',since:now-2*3600-60}
  tools['claude-desktop']={...row,state:'running',detail:'process_running',since:now-3*day-60}
  tools.chatgpt={...row,state:'running',detail:'process_running',since:now-600}
  tools['claude-duet']={...row,state:'available',detail:'busy_inside',since:now-3600-60}
  tools['devin-desktop']={...row,state:'failed',detail:'app_stays_open',since:now-3600}
  tools.cursor={...row,state:'manual',detail:'use_vendor_updater',since:now-2*day-60}
  tools['lm-studio']={...row,state:'manual',detail:'use_vendor_updater',since:now-3600}
  fixture.tools.push('grok-bot','claude-desktop','chatgpt','claude-duet','devin-desktop','cursor','lm-studio')
  await page.goto('/')
  await visit(page,'Updates')
  const line=(name:string)=>page.getByRole('table').getByRole('row',{name})
  await expect(line('Grokbot')).toContainText(/1\.15\.0.*Waits for a restart.*For 2h 1m/)
  await expect(line('Claude Desktop')).toContainText('Not downloaded for 3d 0h')
  await expect(line('ChatGPT')).toContainText('Quit and check again')
  await expect(line('Claude Duet')).toContainText(/Waits for a restart.*For 1h 1m, something works in it/)
  await expect(line('Devin')).toContainText('It did not end when asked')
  await expect(line('Grok Build Desktop')).toContainText('Not downloaded for 2d 0h')
  await expect(line('LM Studio')).toContainText('Use the vendor updater')
  await expect(line('LM Studio')).not.toContainText('Not downloaded')
  await line('Grokbot').scrollIntoViewIfNeeded()
  await shot(page,'desk-updates-waiting')
})

test('changelogs are collected without a model, read by one worker and shown as short advice',async({page,fixture})=>{
  await page.goto('/')
  await visit(page,'Updates')
  const news=page.getByRole('region',{name:'What’s new'})
  await expect(news.getByText(/follow the official changelogs/)).toBeVisible()
  await button(news,'Check changelogs').click()
  await expect(news.getByText('3 new entries')).toBeVisible()
  await expect(news.getByText('1 unavailable')).toBeVisible()
  expect(fixture.calls.some(c=>c.op==='newsRead')).toBe(false)
  await button(news,'Read them').click()
  await expect(news.getByRole('heading',{name:'The example flag is retired next month.'})).toBeVisible()
  await expect(news.locator('.newsItem code')).toHaveText('--new-flag')
  await expect(news.getByText('Check compatibility',{exact:true})).toBeVisible()
  await expect(news.getByText('Spool compatibility is not yet verified.',{exact:true})).toBeVisible()
  await expect(news.getByText('Provider change',{exact:true})).toBeVisible()
  await expect(news.getByText('No Spool code change identified.',{exact:true})).toBeVisible()
  await expect(news.getByText('Potential inspiration; no Spool code change suggested.',{exact:true})).toBeVisible()
  await expect(news.getByText('Will break',{exact:true})).toHaveCount(0)
  await expect(news.getByText(/Provider notes are signals/)).toBeVisible()
  // Text from outside never becomes a link that a click could follow.
  await expect(news.getByRole('link')).toHaveCount(0)
  await news.locator('summary').click()
  await shot(page,'desk-news')
  await news.getByRole('button',{name:'Dismiss'}).first().click()
  await expect(news.getByRole('heading',{name:/example flag/})).toHaveCount(0)
  expect(fixture.calls.filter(c=>c.op.startsWith('news')).map(c=>c.op)).toEqual(['news','newsCheck','newsRead','newsDismiss'])
})

test('the page Updates begins with the answer, one list of software, and the self-update switch',async({page,fixture})=>{
  await page.goto('/')
  await visit(page,'Updates')
  const itself=page.getByRole('region',{name:'Spool itself'}),turned=itself.getByRole('switch',{name:'Spool updates itself'})
  await expect(itself.getByRole('heading',{name:'Everything is current',exact:true})).toBeVisible()
  await expect(itself.getByText('Checked 5m ago.',{exact:true})).toBeVisible()
  await expect(page.getByRole('table').getByRole('row').filter({hasText:'App 0.1.0, command line 0.1.0'})).toContainText('This computer')
  await expect(page.getByRole('table').getByRole('row').filter({hasText:'Worker 0.1.0'})).toContainText('studio')
  await itself.getByText('New in Spool 0.1.0').click()
  await expect(itself.getByText('Jobs start twice as fast')).toBeVisible()
  await shot(page,'desk-updates')
  await turned.click()
  await expect(itself.getByRole('heading',{name:'Spool does not update itself',exact:true})).toBeVisible()
  await expect(itself.getByText('You turned that off.')).toBeVisible()
  await expect(turned).not.toBeChecked()
  expect(fixture.calls.filter(c=>c.op==='updateItself')).toEqual([{op:'updateItself',on:false}])
  // What waits here is the answer, and each other computer says it for itself.
  const waits='0.2.0 is ready for the app. It starts once nobody uses the old one',[local,studio]=fixture.spool.computers
  fixture.spool={...fixture.spool,on:true,latest:'0.2.0',ready:'0.2.0',answer:waits+'. One more computer waits.',
    computers:[{...local,waits},{...studio,waits:'An agent works there'}]}
  await tell(page,fixture.spool)
  await expect(itself.getByRole('heading',{name:'0.2.0 is ready for the app',exact:true})).toBeVisible()
  await expect(itself.getByText(/It starts once nobody uses the old one/)).toHaveCount(1)
  await expect(page.getByRole('table').getByRole('row').filter({hasText:'Worker 0.1.0'})).toContainText('An agent works there')
  await expect(button(itself,'Restart now')).toBeVisible()
  await shot(page,'desk-updates-ready')
  // A version that failed is not tried again without a click.
  const failed='0.2.0 could not be installed as the app. 0.1.0 stays until the next version. The new one could not take its place'
  fixture.spool={...fixture.spool,ready:null,failed,answer:failed+'.'}
  await tell(page,fixture.spool)
  await button(itself,'Try again').click()
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='upkeep'&&c.refresh).length).toBe(1)
})

test('one inventory brings all machine receipts together without expanding maintenance scope',async({page,fixture})=>{
  const now=fixture.snapshot.as_of
  fixture.spool.computers=[
    {id:'local',has:'App 0.1.0, command line 0.1.0',waits:null,state:'current'},
    {id:'studio',has:'Worker 0.1.0',waits:'The old worker is in use',state:'waiting',at:now},
    {id:'hosted example',has:'Spool 0.1.0, as it said 1h ago',waits:null,state:'current',at:now-3600},
  ]
  fixture.workspace.maintenance=approval
  await page.goto('/')
  await visit(page,'Updates')
  const table=page.getByRole('table',{name:'Software on all machines'})
  await expect(page.getByRole('table')).toHaveCount(1)
  const row=(text:string)=>table.getByRole('row').filter({hasText:text})
  await expect(row('App 0.1.0, command line 0.1.0')).toContainText('Self-update on')
  await expect(row('Worker 0.1.0')).toContainText('The old worker is in use')
  await expect(row('as it said 1h ago')).toContainText('Not reported')
  await expect(row('as it said 1h ago')).not.toContainText(/Up to date|Approved/)
  await expect(row('1.2.3')).toContainText('Approved')
  await expect(table.getByRole('row').filter({hasText:'Codex CLI'}).filter({hasText:'studio'})).toContainText('Excluded')
  await page.getByRole('button',{name:/^hosted example/}).click()
  await expect(page.getByRole('table',{name:'Software on hosted example'})).toContainText('as it said 1h ago')
  await expect(page.getByText('hosted example: provider software not checked.')).toBeVisible()
  await page.getByRole('button',{name:'All machines'}).click()
  await expect(table).toContainText('App 0.1.0, command line 0.1.0')
  // The read-only inventory includes reported machines, but the existing
  // approved-host editor must not include any new machine from those receipts.
  await button(page,'Edit scope').click()
  await expect(page.getByRole('checkbox',{name:/Include connected machines/}).locator('..')).toContainText('studio')
  await expect(page.getByRole('checkbox',{name:/Include connected machines/}).locator('..')).not.toContainText('hosted example')
  await button(page,'Cancel').click()
  expect(fixture.calls.filter(c=>c.op==='maintenance'||c.op==='maintain'||c.op==='restart'||c.op==='updateItself')).toEqual([])
  await shot(page,'desk-updates-unified-light')
  await page.evaluate(()=>{document.documentElement.dataset.theme='dark'})
  await shot(page,'desk-updates-unified-dark')
  const hide=button(page,'Hide leader')
  if(await hide.isVisible())await hide.click()
  await page.setViewportSize({width:480,height:800})
  await row('App 0.1.0, command line 0.1.0').scrollIntoViewIfNeeded()
  expect(await page.locator('.upTable').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  await expect(row('App 0.1.0, command line 0.1.0')).toBeVisible()
  await shot(page,'desk-updates-unified-narrow-dark')
})

test('without a trusted factory the page still says whether Spool is current',async({page,fixture})=>{
  fixture.workspace.access.trusted=false
  await page.goto('/')
  await visit(page,'Updates')
  await tell(page,fixture.spool)
  await expect(page.getByRole('heading',{name:'Everything is current'})).toBeVisible()
  await page.getByRole('switch',{name:'Spool updates itself'}).click()
  await expect(page.getByRole('heading',{name:'Spool does not update itself'})).toBeVisible()
})

/** The app says this once a minute. */
const tell=(page:Page,spool:Renewal)=>page.evaluate(detail=>{window.dispatchEvent(new CustomEvent('spool-update',{detail}))},spool)
const minutes=(page:Page,n:number)=>page.clock.fastForward(n*60_000)

const waitingUpdate=(spool:Renewal):Renewal=>({...spool,latest:'0.2.0',ready:'0.2.0',works:true,
  answer:'0.2.0 is ready for the app. It starts once the agents make a pause.'})

test('a staged update shows the work in this queue and opens it without interrupting jobs',async({page,fixture})=>{
  const {queue}=fixture.snapshot
  fixture.spool=waitingUpdate(fixture.spool)
  queue.consumer_active=true
  queue.counts=queue.all_counts={running:9}
  queue.jobs=Array.from({length:9},(_,i)=>({id:'build-'+i,run:'q-build-'+i,priority:0,status:'running',action:'solo',writer:'codex',
    handoffs:0,units:1,submitted_ns:0,updated_at:fixture.snapshot.as_of,pending:true,binding:null,candidate_sha256:null,
    evidence_recorded:false,learned:false,reason:null,pool_sha256:pool}))
  await page.goto('/')
  await visit(page,'Updates')
  await expect(button(page,'Check for updates')).toBeEnabled()
  await shot(page,'desk-update-queue')
  const wait=page.getByRole('group',{name:'Update wait'})
  await expect(wait).toContainText('This queue reports 9 running jobs.')
  await expect(wait).toContainText('every registered factory on this computer')
  await expect(button(page,'Restart now')).toHaveCount(0)
  const hide=button(page,'Hide leader')
  if(await hide.isVisible())await hide.click()
  await page.setViewportSize({width:480,height:800})
  await page.evaluate(()=>{document.documentElement.dataset.theme='dark'})
  await expect(button(wait,'View queue')).toBeVisible()
  expect(await wait.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  await shot(page,'desk-update-queue-narrow')
  await button(wait,'View queue').press('Enter')
  await expect(page.getByRole('heading',{name:'Working now'})).toBeVisible()
  await expect(page.locator('table.jobs tbody tr')).toHaveCount(9)
  onlyStatus(fixture.calls,1)
  expect(fixture.calls.some(c=>c.op==='control')).toBe(false)
})

test('a staged update distinguishes a quiet queue from an unknown reading and restart availability',async({page,fixture})=>{
  const s=fixture.snapshot
  fixture.spool=waitingUpdate(fixture.spool)
  await page.clock.install({time:s.as_of*1000})
  s.as_of-=20
  await page.goto('/')
  await visit(page,'Updates')
  const wait=page.getByRole('group',{name:'Update wait'})
  await expect(wait).toContainText('This queue reports no running jobs.')
  await expect(button(page,'Restart now')).toHaveCount(0)
  // Only the queue reading goes stale. An idle queue cannot clear the restart barrier.
  await page.clock.fastForward(11_000)
  await expect(wait).toContainText('Current queue activity is unknown.')
  s.as_of=fixture.upkeepAt=Math.floor(await page.evaluate(()=>Date.now())/1000)
  s.queue.counts.running=1
  await soon(page,expect=>expect(wait).toContainText('This queue reports 1 running job.'))
  fixture.readLost=true
  await soon(page,expect=>expect(wait).toContainText('Current queue activity is unknown.'))
  await expect(button(wait,'View queue')).toHaveCount(0)
  fixture.readLost=false
  s.as_of=fixture.upkeepAt=Math.floor(await page.evaluate(()=>Date.now())/1000)
  s.queue.unreadable=1
  s.queue.counts.running=2
  await soon(page,expect=>expect(page.getByLabel('Queue update hold')).toContainText('No update hold in the last queue reading.'))
  await expect(wait).toContainText('Current queue activity is unknown.')
  s.queue.unreadable=0
  await soon(page,expect=>expect(wait).toContainText('This queue reports 2 running jobs.'))
  await expect(button(page,'Restart now')).toHaveCount(0)
  fixture.spool={...fixture.spool,works:false,answer:'0.2.0 is ready for the app. It starts once nobody uses the old one.'}
  await tell(page,fixture.spool)
  await expect(wait).toHaveCount(0)
  await expect(button(page,'Restart now')).toBeVisible()
  // An announcement about this computer cannot bind one pool's jobs to another pool's report.
  s.pool_sha256='f'.repeat(64)
  await soon(page,expect=>expect(page.getByRole('alert')).toContainText('The factory changed.'))
  await tell(page,waitingUpdate(fixture.spool))
  await expect(button(page,'Restart now')).toHaveCount(0)
  await expect(wait).toHaveCount(0)
  expect(fixture.calls.filter(c=>['restart','control','work','updateItself','maintain','maintenance'].includes(c.op)||c.op==='upkeep'&&c.refresh)).toEqual([])
})

test('Updates withdraws Restart now when work begins for the same staged version',async({page,fixture})=>{
  const [local,studio]=fixture.spool.computers
  const read=(works:boolean)=>{
    const waits='0.2.0 is ready for the app. It starts once '+(works?'the agents make a pause':'nobody uses the old one')
    const here={...local,waits}
    fixture.spool={...fixture.spool,latest:'0.2.0',ready:'0.2.0',works,answer:waits+'.',computers:[here,studio]}
    // The app announces only this computer. Updates also knows about the others.
    return tell(page,{...fixture.spool,computers:[here]})
  }
  await page.clock.install()
  await page.goto('/')
  await read(false)
  await visit(page,'Updates')
  const itself=page.getByRole('region',{name:'Spool itself'}),restart=button(itself,'Restart now')
  const check=button(itself,'Check for updates')
  await expect(check).toBeEnabled()
  await expect(restart).toBeVisible()
  const conditions=itself.getByText('Automatic restart also waits for', {exact:false})
  await expect(conditions).toContainText('5 minutes (1 minute when hidden) of inactivity')
  await expect(conditions).toContainText('no open dialogs or unsaved text')
  await expect(conditions).toContainText('unfinished app operations to end')
  await expect(conditions).toContainText('another automatic attempt can wait up to an hour')
  // A poll has seen the idle factory but its reply is still on the way.
  let release=()=>{}
  fixture.upkeepReply=new Promise(done=>{release=done})
  await page.clock.fastForward(20_000)
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='upkeep').length).toBe(2)
  await expect(check).toBeDisabled()
  await read(true)
  await expect(restart).toHaveCount(0)
  await expect(conditions).toHaveCount(0)
  await expect(itself).toContainText('It starts once the agents make a pause.')
  await expect(page.getByRole('table')).toContainText('Worker 0.1.0')
  await shot(page,'desk-updates-working')
  release()
  await expect(check).toBeEnabled()
  await expect(restart).toHaveCount(0)
  // A later poll sees work too. The next idle announcement should refresh it at once.
  studio.has='Worker 0.1.1'
  await page.clock.fastForward(20_000)
  await expect(page.getByRole('table')).toContainText(studio.has)
  await expect(restart).toHaveCount(0)
  await read(false)
  await expect(restart).toBeVisible()
  await expect(itself).toContainText('It starts once nobody uses the old one.')
  fixture.spool={...fixture.spool,agreed:true}
  await tell(page,fixture.spool)
  await expect(conditions).toContainText('1 minute of inactivity')
  expect(fixture.calls.filter(c=>['restart','work','updateItself','maintain','maintenance'].includes(c.op)||c.op==='upkeep'&&c.refresh)).toEqual([])
})

for(const change of ['withdrawn','new target','off','changed pool','changed pool ready'] as const)test('Updates keeps the newer local version receipt over a deferred fleet read: '+change,async({page,fixture})=>{
  const [local,studio]=fixture.spool.computers
  const old={...fixture.spool,latest:'0.2.0',ready:'0.2.0',works:false,answer:'0.2.0 is ready for the app. It starts once nobody uses the old one.',computers:[local,studio]}
  fixture.spool=old
  await page.clock.install()
  await page.goto('/')
  await tell(page,{...old,computers:[local]})
  await visit(page,'Updates')
  const itself=page.getByRole('region',{name:'Spool itself'}),check=button(itself,'Check for updates'),restart=button(itself,'Restart now')
  await expect(check).toBeEnabled()
  await expect(restart).toBeVisible()
  let release=()=>{}
  fixture.upkeepReply=new Promise(done=>{release=done})
  await page.clock.fastForward(20_000)
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='upkeep').length).toBe(2)
  await expect(check).toBeDisabled()
  const changedPool=change.startsWith('changed pool'),newReady=change==='new target'||change==='changed pool ready'
  const next:Renewal=newReady?{...old,latest:'0.3.0',ready:'0.3.0',answer:'0.3.0 is ready for the app. It starts once nobody uses the old one.'}
    :change==='off'?{...old,on:false,ready:null,answer:'Spool does not update itself. You turned that off.'}
    :{...old,ready:null,failed:'The new one could not take its place',answer:'The new one could not take its place. Try again later.'}
  fixture.spool=next
  const view=async()=>{
    await expect(itself.getByRole('heading',{level:1})).toHaveText(next.answer.split('. ')[0])
    await expect(restart).toHaveCount(newReady?1:0)
    if(changedPool)await expect(page.locator('main')).not.toContainText(studio.has)
    else await expect(page.getByRole('table')).toContainText(studio.has)
  }
  try{
    await tell(page,{...next,computers:change==='changed pool ready'?[local,studio]:[local]})
    if(changedPool){
      fixture.snapshot.pool_sha256='3'.repeat(64)
      await page.clock.fastForward(5000)
      await expect(page.getByText('The factory changed. Reload its status before continuing.')).toBeVisible()
    }
    await view()
  }finally{release()}
  if(changedPool)await expect(button(itself,newReady?'Check for updates':'Try again')).toBeDisabled()
  else await expect(button(itself,change==='withdrawn'?'Try again':'Check for updates')).toBeEnabled()
  await view()
  expect(fixture.calls.filter(c=>['restart','work','updateItself','maintain','maintenance'].includes(c.op)||c.op==='upkeep'&&c.refresh)).toEqual([])
})

test('a restart waits until nobody uses the app and nothing would be lost',async({page,fixture})=>{
  const restarts=()=>fixture.calls.filter(c=>c.op==='restart')
  const ready={...fixture.spool,latest:'0.2.0',ready:'0.2.0'}
  let answered=(_:unknown)=>{}
  fixture.answer=new Promise(done=>{answered=done})
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Queue')
  await page.getByRole('button',{name:/^Failed/}).click()
  const box=page.getByRole('textbox',{name:'Message the leader'})
  await box.fill('Which jobs')
  await tell(page,ready)
  await expect(page.getByText('Spool 0.2.0 is ready. It restarts by itself once nobody uses it.')).toBeVisible()
  await shot(page,'desk-update-ready')
  // Somebody was here a moment ago.
  await minutes(page,4)
  await tell(page,ready)
  // A question is open, and its answer would be lost.
  await box.press('Enter')
  await minutes(page,6)
  await tell(page,ready)
  await page.waitForTimeout(1500)
  expect(restarts()).toEqual([])
  answered({id:'lead-x',status:'verified'})
  await expect(box).toBeEnabled()
  await box.fill('Which jobs failed, and')
  // A dialog is open.
  await page.keyboard.press('ControlOrMeta+k')
  await expect(page.getByRole('dialog')).toBeVisible()
  await minutes(page,6)
  await tell(page,ready)
  await page.waitForTimeout(1500)
  expect(restarts()).toEqual([])
  await page.keyboard.press('Escape')
  // A text that the page cannot bring back.
  await page.evaluate(()=>document.querySelector('main')!.insertAdjacentHTML('beforeend','<input id="other" type="email" value="not@yet.saved">'))
  await minutes(page,6)
  await tell(page,ready)
  await page.waitForTimeout(1500)
  expect(restarts()).toEqual([])
  await page.evaluate(()=>document.getElementById('other')!.remove())
  // An agent works, and an exchange would break that.
  await tell(page,{...ready,works:true})
  await expect(page.getByText('It restarts by itself once the agents make a pause.')).toBeVisible()
  await expect(button(page,'Restart now')).toHaveCount(0)
  await page.waitForTimeout(1500)
  expect(restarts()).toEqual([])
  await tell(page,ready)
  await expect.poll(()=>restarts().length).toBe(1)
  const [{page:stands}]=restarts() as Extract<Operation,{op:'restart'}>[]
  expect(stands.kept).toMatchObject({page:'queue','queue.filter':'Failed','leader.text':'Which jobs failed, and',panel:true})
})

test('a newer update reading cancels a pending automatic restart retry',async({page,fixture})=>{
  const restarts=()=>fixture.calls.filter(c=>c.op==='restart').length
  const ready={...fixture.spool,latest:'0.2.0',ready:'0.2.0'}
  await page.clock.install()
  await page.goto('/')
  await minutes(page,6)
  // The first idle announcement asks for a restart, but work is half done.
  // Its retry must use the newest announcement, not the captured idle state.
  for(const next of [{...ready,works:true},{...ready,ready:null,on:false},{...ready,ready:'0.3.0',latest:'0.3.0'}]){
    const before=restarts()
    fixture.halfDone=true
    await tell(page,ready)
    await expect.poll(restarts).toBe(before+1)
    await tell(page,next)
    fixture.halfDone=false
    await page.clock.runFor(1500)
    await page.waitForTimeout(100)
    expect(restarts()).toBe(before+1)
  }
  // A fresh idle announcement may start the same way once more.
  const before=restarts()
  await tell(page,ready)
  await expect.poll(restarts).toBe(before+1)
})

test('Restart now does not wait for rest, only for what is half done',async({page,fixture})=>{
  const restarts=()=>fixture.calls.filter(c=>c.op==='restart').length
  fixture.halfDone=true
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Queue')
  await tell(page,{...fixture.spool,ready:'0.2.0'})
  await button(page,'Restart now').click()
  await soon(page,expect=>expect(page.getByRole('alert')).toContainText('once it has done what it is doing'))
  // It gives up after some seconds. A try with another request on its way asks for nothing.
  const tried=restarts()
  expect(tried).toBeGreaterThan(0)
  expect(tried).toBeLessThanOrEqual(20)
  await minutes(page,1)
  expect(restarts()).toBe(tried)
  fixture.halfDone=false
  await button(page,'Restart now').click()
  await expect.poll(restarts).toBe(tried+1)
})

test('an update that macOS asks about comes with a click, and soon if agents worked then',async({page,fixture})=>{
  const restarts=()=>fixture.calls.filter(c=>c.op==='restart').length
  const waits='The app needs you for 0.2.0. macOS asks once more what Spool may read, so install it when you can answer'
  const asks={...fixture.spool,latest:'0.2.0',asks:true,answer:waits+'.'}
  fixture.spool={...asks,works:true}
  await page.clock.install()
  await page.goto('/')
  await tell(page,asks)
  // The inbox says it, so no line above each page does.
  await expect(page.locator('.renewal')).toHaveCount(0)
  await minutes(page,10)
  await tell(page,asks)
  await page.waitForTimeout(1500)
  expect(restarts()).toBe(0)
  await visit(page,'Updates')
  await tell(page,fixture.spool)
  await expect(page.getByRole('heading',{name:'The app needs you for 0.2.0',exact:true})).toBeVisible()
  await shot(page,'desk-updates-asks')
  await button(page,'Install now').click()
  await expect(button(page,'Install now')).toHaveCount(0)
  expect(fixture.calls.filter(c=>c.op==='updateItself')).toEqual([{op:'updateItself'}])
  await page.waitForTimeout(1500)
  expect(restarts()).toBe(0)
  await minutes(page,2)
  await tell(page,{...fixture.spool,works:false})
  await expect.poll(restarts).toBe(1)
  // Nobody has to wait for a pause that is there.
  fixture.spool=asks
  await page.reload()
  await visit(page,'Updates')
  await tell(page,asks)
  await button(page,'Install now').click()
  await expect.poll(restarts).toBe(2)
})

test('a pool from a newer Spool offers the update',async({page,fixture})=>{
  fixture.foreign='parse pool.json: Spool 0.1.0 does not know `later` in line 9. Check the spelling, or bring a newer Spool with `spool upkeep self update`'
  fixture.spool={...fixture.spool,latest:'0.2.0'}
  await page.goto('/')
  const alert=page.getByRole('alert')
  await expect(alert).toContainText('does not know `later`')
  // A build of one's own has no newer one.
  await tell(page,{...fixture.spool,on:null})
  await expect(button(alert,'Update Spool')).toHaveCount(0)
  await tell(page,fixture.spool)
  await shot(page,'desk-newer-pool')
  await button(alert,'Update Spool').click()
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='restart').length).toBe(1)
  expect(fixture.calls.filter(c=>c.op==='updateItself')).toEqual([{op:'updateItself'}])
})

const stood=(page:Page,kept:Record<string,unknown>,scroll=0)=>page.addInitScript(([kept,scroll])=>{
  Object.assign(window,{spoolStood:{kept,scroll}})
  localStorage.setItem('spool.version',localStorage.getItem('spool.version')??'0.0.9')
},[kept,scroll] as const)

test('a restart that brought nothing is not repeated for an hour',async({page,fixture})=>{
  const restarts=()=>fixture.calls.filter(c=>c.op==='restart').length
  await page.clock.install()
  await stood(page,{page:'queue'})
  await page.goto('/')
  await expect(page.getByRole('heading',{name:'Queue',exact:true})).toBeVisible()
  await minutes(page,50)
  await tell(page,{...fixture.spool,ready:'0.2.0'})
  await page.waitForTimeout(1500)
  expect(restarts()).toBe(0)
  await minutes(page,20)
  await tell(page,{...fixture.spool,ready:'0.2.0'})
  await expect.poll(restarts).toBe(1)
})

test('what somebody wrote for one factory does not come up in another',async({page,fixture})=>{
  // The disk with the first one is not there any more.
  fixture.gone=true
  await stood(page,{page:'queue','leader.text':'Half a question','queue.filter':'Failed',panel:true})
  await page.goto('/')
  await button(page,'Open an existing factory').click()
  await expect(page.getByRole('textbox',{name:'Message the leader'})).toHaveValue('')
  await visit(page,'Queue')
  await expect(page.getByRole('button',{name:/^Failed/})).toHaveAttribute('aria-pressed','false')
})

test('an old window does not take the version of a new engine for its own',async({page,fixture})=>{
  await page.goto('/')
  await visit(page,'Queue')
  await tell(page,{...fixture.spool,window:'0.1.0'})
  await tell(page,{...fixture.spool,version:'0.2.0',window:'0.1.0'})
  await expect(page.getByText('Spool 0.2.0 is installed, and this window is still 0.1.0. Quit Spool and open it again.')).toBeVisible()
  await expect(page.getByText('This is Spool 0.2.0 now.')).toHaveCount(0)
  // Opened again, it is the new one.
  await page.reload()
  await visit(page,'Queue')
  await tell(page,{...fixture.spool,version:'0.2.0',window:'0.2.0'})
  await expect(page.getByText('This is Spool 0.2.0 now.')).toBeVisible()
})

test('after a restart the app stands where it stood and says what is new',async({page,fixture})=>{
  await page.setViewportSize({width:1200,height:580})
  await stood(page,{page:'updates','upkeep.host':'studio','leader.text':'Half a question',panel:true},160)
  await page.goto('/')
  await expect(page.getByRole('heading',{name:'Updates',exact:true})).toBeVisible()
  await expect(page.getByRole('textbox',{name:'Message the leader'})).toHaveValue('Half a question')
  await expect(page.getByRole('button',{name:/^studio/})).toHaveAttribute('aria-pressed','true')
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollTop)).toBe(160)
  expect(fixture.calls.filter(c=>c.op==='resumed')).toHaveLength(1)
  await visit(page,'Queue')
  await tell(page,fixture.spool)
  await expect(page.getByText('This is Spool 0.1.0 now. New: Jobs start twice as fast')).toBeVisible()
  await shot(page,'desk-updated')
  await button(page,'What is new').click()
  await expect(page.getByRole('heading',{name:'Everything is current'})).toBeVisible()
  await visit(page,'Queue')
  await expect(page.getByText('This is Spool 0.1.0 now.')).toHaveCount(0)
  // Later that is long ago. A reload begins as usual, and only what nobody has sent is still there.
  await page.reload()
  await expect(page.getByRole('textbox',{name:'Message the leader'})).toHaveValue('Half a question')
  await expect(page.getByRole('heading',{name:'Updates',exact:true})).toHaveCount(0)
})

test('what an older version kept can never keep a newer one from opening',async({page,fixture})=>{
  await stood(page,{page:'queue','queue.filter':'A filter of long ago'})
  await page.goto('/')
  await expect(page.getByRole('textbox',{name:'Message the leader'})).toBeVisible()
  await visit(page,'Queue')
  await expect(page.getByRole('heading',{name:'Queue',exact:true})).toBeVisible()
  expect(fixture.calls.some(c=>c.op==='resumed')).toBe(true)
})

test('machine history and disk space share the keyboard cursor, and a filling disk says when it is full',async({page,fixture})=>{
  await page.goto('/')
  await visit(page,'Compute')
  const slider=page.getByRole('slider',{name:'Readings over time'})
  // What the system would give back counts as free.
  await expect(slider).toHaveAttribute('aria-valuetext',/Disk available 29 GiB/)
  await expect(page.locator('.computeDetails')).toContainText('128 GiB total9 GiB free now')
  await expect(page.getByText('Disk full in 4h 0m at 7 GiB an hour')).toBeVisible()
  await slider.press('ArrowLeft')
  await expect(slider).toHaveAttribute('aria-valuetext',/CPU busy 12%.*Disk available 31 GiB/)
  await button(page,'Latest').click()
  // An older reading says its age and raises no alarm.
  const studio=page.getByRole('button',{name:/^studio, Last Normal/})
  await expect(studio.locator('.status.dim')).toHaveText('Last Normal2m ago')
  await studio.click()
  await expect(page.getByRole('region',{name:'studio details'})).toContainText('Saved ')
  await expect(page.getByRole('region',{name:'studio details'})).toContainText('Last disk forecast is not current')
  await expect(page.locator('.computeFleet .warn')).toHaveCount(0)
  await page.getByRole('button',{name:/^This computer,/}).click()
  await button(page,'1 configured worker').click()
  await expect(page.locator('.rsName')).toHaveText(['Codex','This computer'])
  // Reading every file is not for a page that is only opened.
  expect(fixture.calls.some(c=>c.op==='storage')).toBe(false)
})

test('one computer still has its row, and before the first check the page asks for it once',async({page,fixture})=>{
  const local=fixture.compute.machines.local as {sample:ComputeSample}
  fixture.compute.machines={local}
  await page.goto('/')
  await visit(page,'Compute')
  await expect(page.getByRole('slider',{name:'Readings over time'})).toBeVisible()
  await expect(page.getByRole('region',{name:'Computers'}).locator('.computeMachine')).toHaveCount(1)
  // A computer that never swapped has no line for it.
  await expect(page.locator('.computeLabels')).toContainText('RAM used')
  await expect(page.locator('.computeLabels')).not.toContainText('Swap')
  fixture.compute.machines={local:{...local,sample:{...local.sample,swap_used_bytes:1e9},trend:[]}}
  await page.reload()
  await visit(page,'Compute')
  await expect(page.locator('.computeLabels')).toContainText('Swap used')
  fixture.compute.machines={local:{sample:null,scan_failed:false,fresh:false,workers:['codex'],trend:[]}}
  await page.reload()
  await visit(page,'Compute')
  await expect(page.getByText('Not read yet.')).toBeVisible()
  await expect(page.locator('.computeView .empty')).toHaveCount(1)
  await expect(page.locator('.computeView')).not.toContainText('—')
})

test('disk availability and immediate free are separate, and missing or future observations stay historical',async({page,fixture})=>{
  const local=fixture.compute.machines.local as {sample:ComputeSample;fresh:boolean;scan_failed:boolean;workers:string[];trend:ComputeSample[]}
  fixture.compute.spool={cores_in_use:0,cores_allowed:6,cores_left:2,work_waits:false}
  await page.goto('/')
  await visit(page,'Compute')
  const work=page.getByRole('region',{name:'Checks and builds on this computer'})
  await expect(work.locator('.lead')).toHaveText('0 of 6 slots reserved')
  await expect(page.getByRole('button',{name:/^This computer,/})).toContainText('1 configured worker')
  await expect(page.getByRole('button',{name:/^This computer,/})).toContainText('41%')
  await expect(page.getByRole('slider',{name:'Readings over time'})).toHaveAttribute('aria-valuetext',/Disk available 29 GiB/)
  await expect(page.locator('.computeDetails')).toContainText('9 GiB free now')
  await expect(page.locator('.computeFacts')).toContainText('available may include reclaimable space')
  const future={...local.sample,observed_at:local.sample.observed_at+3600}
  fixture.compute.machines={local:{...local,trend:[local.sample,future]}}
  await page.reload()
  await visit(page,'Compute')
  await expect(page.getByRole('region',{name:'This computer details'})).toContainText('The last plotted reading does not match the current machine sample.')
  await expect(page.locator('.computeDetails')).toContainText('9 GiB free then')
  await expect(page.getByText(/Disk full in/)).toHaveCount(0)
  fixture.compute.machines={local:{...local,trend:[future],sample:future}}
  fixture.compute.as_of=future.observed_at
  Reflect.deleteProperty(fixture.compute,'spool')
  await page.reload()
  await visit(page,'Compute')
  await expect(page.getByText('Local check and build policy unavailable.')).toBeVisible()
  await expect(page.getByRole('region',{name:'This computer details'})).toContainText('Observation time is ahead of this clock.')
  await expect(page.locator('.computeDetails')).toContainText('9 GiB free then')
  await expect(page.getByText(/Disk full in/)).toHaveCount(0)
  expect(fixture.calls.some(c=>c.op==='storage'||c.op==='compute'&&c.cores!==undefined)).toBe(false)
})

test('the page says what Spool takes of this computer, and a person sets how much that may be',async({page,fixture})=>{
  const words='oMLX holds 18.8 GB of memory and has not worked for 3h 12m. With an Idle Timeout in its settings it gives that back by itself.'
  fixture.compute.machines.local={...fixture.compute.machines.local,idle_models:[words]}
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Compute')
  await expect(page.getByRole('region',{name:'This computer details'})).toContainText(words)
  const work=page.getByRole('region',{name:'Checks and builds on this computer'}),cores=work.getByRole('combobox',{name:'Cores that Spool may use'})
  const answer=work.locator('.lead')
  await expect(answer).toHaveText('5 of 6 slots reserved')
  await expect(work).toContainText('2 outside this check and build limit')
  await expect(work).toContainText('Not agent jobs or measured CPU use')
  await expect(work).toContainText('Some checks or builds wait.')
  await expect(cores.locator('option')).toHaveCount(8)
  await expect(cores.locator('option:checked')).toHaveText('6 cores, as usual')
  await shot(page,'compute-work')
  // It stays true while somebody looks at it, whether or not computers are monitored.
  fixture.compute.spool={cores_in_use:3,cores_allowed:6,cores_left:2,work_waits:false}
  await page.clock.fastForward(10000)
  await expect(answer).toHaveText('3 of 6 slots reserved')
  fixture.compute.spool={cores_in_use:7,cores_allowed:6,cores_left:2,work_waits:true}
  await page.clock.fastForward(10000)
  await expect(answer).toHaveText('7 of 6 slots reserved')
  await expect(work).toContainText('Reservations exceed the current limit')
  await cores.selectOption('1 core')
  await expect(answer).toHaveText('0 of 1 slot reserved')
  await expect(work).not.toContainText('Some checks or builds wait')
  await cores.selectOption('7 cores')
  await expect(answer).toHaveText('0 of 7 slots reserved')
  await cores.selectOption('8 cores')
  await expect(answer).toHaveText('0 of 8 slots reserved')
  await cores.selectOption('6 cores, as usual')
  await expect(answer).toHaveText('0 of 6 slots reserved')
  expect(fixture.calls.flatMap(c=>c.op==='compute'&&c.cores!==undefined?[c]:[])).toEqual(
    [1,7,8,0].map(cores=>({op:'compute',refresh:false,cores})))
})

test('storage tells what takes the space and frees it on one computer when asked',async({page,fixture})=>{
  await page.goto('/')
  await visit(page,'Compute')
  const calls=()=>fixture.calls.filter(c=>c.op==='storage')
  await button(page,'Measure storage').click()
  const studio=page.getByRole('table',{name:'Storage of studio'}),builds=studio.getByRole('row',{name:/^Builds kept/})
  await expect(builds).toHaveText('Builds kept by spool check23 GiB20 GiB+3 GiB')
  await expect(studio.getByRole('row',{name:/^What others left/})).toContainText('210 GiB')
  const work=page.getByRole('row',{name:/^Jobs and runs of this factory/})
  await expect(work).toHaveCount(1)
  await expect(work).toHaveText('Jobs and runs of this factory1.5 GiB0 B')
  await expect(page.getByText('Spool keeps the 19,754 jobs and runs of this factory in .spool on purpose, and nothing removes them.')).toBeVisible()
  await expect(page.getByText('Not searched: ~/old is not there.')).toHaveCount(2)
  await expect(page.getByText('"storage": {"studio": {"leftovers": true}}')).toBeVisible()
  const models=page.getByRole('table',{name:/^Local models of/})
  await expect(models).toHaveCount(1)
  await expect(models.getByRole('row')).toHaveText(['Local modelSize',
    'qwen:35bOllama, 21 GiB of memory while it runs, last worked 2h 0m ago34 GiB',
    'maker/coder-30b-instruct-4bitHugging Face, not used. To remove it: hf cache rm model/maker/coder-30b-instruct-4bit15 GiB',
    'Earlier promptsoMLX, not used. To remove it: delete the SSD cache in the dashboard of oMLX16 GiB'])
  await expect(page.getByText('What the pool does not use takes 31 GiB. Spool never removes a model.')).toBeVisible()
  await models.scrollIntoViewIfNeeded()
  await shot(page,'storage-models')
  await page.getByText(/Could not be read/).scrollIntoViewIfNeeded()
  await shot(page,'storage')
  // What others left is not in the offer until the pool file allows it.
  const free=button(page,'Free 21 GiB')
  await expect(free).toHaveCount(2)
  expect(calls()).toEqual([{op:'storage'}])
  await free.last().click()
  await expect(page.getByText(/^20 GiB freed/)).toBeVisible()
  await expect(builds).toContainText('3 GiB')
  expect(calls()).toEqual([{op:'storage'},{op:'storage',host:'studio',free:true}])
  await expect(free).toHaveCount(1)
  fixture.lost=true
  await free.click()
  await expect(page.getByRole('alert')).toContainText('Cleaning did not finish on This computer')
})

test('a live check that fails by itself stays quiet, and one a person asked for says why',async({page,fixture})=>{
  fixture.workspace.access.autoRefresh=fixture.lost=true
  await page.goto('/')
  const refresh=button(page,'Refresh usage and probes')
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='snapshot'&&c.refresh).length).toBe(1)
  await expect(refresh.locator('.spin')).toHaveCount(0)
  await expect(page.getByRole('alert')).toHaveCount(0)
  await refresh.click()
  await expect(page.getByRole('alert')).toContainText('Connection lost')
})

test('a full disk waits for a person, one press from what takes its space',async({page,fixture})=>{
  fixture.snapshot.inbox={done:[],always:[],entries:[{id:'disk-local',kind:'disk',host:'local',ask:'Make room on the disk of this computer.',waiting:2,
    why:'The disk of this computer has 1.1 GB left, and cleaning did not help enough.',answers:[{id:'open',label:'See what takes the space',open:'disk',away:false}]}]}
  await page.goto('/')
  await button(page,'See what takes the space').click()
  await expect(page.getByRole('heading',{name:'Compute',exact:true})).toBeVisible()
})

test('a queue with thousands of jobs shows the newest and more on request',async({page,fixture})=>{
  fixture.snapshot.queue.jobs=Array.from({length:5000},(_,i)=>({id:'job-'+i,run:'job-'+i,priority:0,status:i%2?'verified':'failed',
    action:null,writer:null,handoffs:0,units:1,submitted_ns:0,updated_at:fixture.snapshot.as_of-i,pending:false,binding:null,
    candidate_sha256:null,evidence_recorded:false,learned:false,reason:null,pool_sha256:pool}))
  await page.goto('/')
  await visit(page,'Work queue')
  const rows=page.locator('table.jobs tbody tr')
  await expect(rows).toHaveCount(25)
  await expect(rows.first()).toContainText('job-0')
  await button(page,'Show 50 more').click()
  await expect(rows).toHaveCount(75)
  // Another view of the list starts at its top again.
  await page.getByRole('button',{name:/^Verified/}).click()
  await expect(rows).toHaveCount(25)
  await expect(rows.first()).toContainText('job-1')
})

test('each state of a job says what it means and what to do',async({page,fixture})=>{
  const {snapshot:s,snapshot:{queue}}=fixture
  const job=(id:string,status:string,more:Partial<Job>={}):Job=>({id,run:'q-'+id,priority:0,status,action:null,writer:null,handoffs:0,units:0,
    submitted_ns:0,updated_at:s.as_of,pending:false,binding:null,candidate_sha256:null,evidence_recorded:false,learned:false,reason:null,pool_sha256:pool,...more})
  queue.jobs=[job('next','queued',{pool_sha256:'9'.repeat(64)}),job('later','queued',{why:'studio gets this job, and it should have room in about 4 minutes.'}),
    job('no-room','paused',{reason:'waiting_for_capacity'}),job('nobody','blocked',{reason:'no_eligible_route',why:'Nobody can take this job now.\n  local: no free slots'}),job('no-space','blocked',{reason:'disk_full'}),
    job('no-sign-in','blocked',{reason:'signed_out'}),job('used-up','blocked',{reason:'waiting_for_capacity',why:'Nobody can take this job now.\n  local: quota exhausted in window week'}),job('not-here','blocked',{reason:'other_computer'}),job('gone','blocked',{reason:'plan_unreadable'}),
    job('behind','blocked',{reason:'waits_for_jobs',why:'It starts once next and later have passed.'}),job('two-ways','blocked',{reason:'changes_do_not_fit',why:'The changes of next and later do not go together in a.txt.'}),
    job('other-ways','paused',{reason:'requires_original_mode'}),
    job('odd-check','held',{reason:'execution_error',why:'could not start command ./gradlew'}),job('cut-off','interrupted'),job('no-luck','failed'),job('done','verified',{why:'Only local can start this job now.'}),
    job('left','queued',{pool_sha256:'9'.repeat(64),plan:'steps'}),job('old','verified',{pool_sha256:'9'.repeat(64)})]
  queue.counts={queued:2,paused:1,blocked:4,held:1,interrupted:1,failed:1,verified:1}
  queue.other_pool_pending=1
  await page.goto('/')
  await visit(page,'Work queue')
  const rows=page.locator('table.jobs tbody tr'), row=(id:string)=>rows.filter({has:page.getByRole('button',{name:id,exact:true})})
  await expect(page.locator('.intro p')).toHaveText(['The queue is not running','2 queued jobs. 4 blocked jobs, 1 paused job, 1 interrupted job, 1 held job.'])
  for(const [id,why] of [['odd-check','The check itself broke. Repair it, then try again.'],['left','It was approved for the pool as it was, so nobody takes it.']])await expect(row(id)).toContainText(why)
  // Those that wait stand under what they wait for, and all of it is a word away.
  for(const [id,on,why] of [['next','until the queue runs','It starts when you run the queue.'],['later','until the queue runs','It starts when you run the queue.'],['no-room','for room on an account','No account has room for it now.'],['used-up','for room on an account','No account has room for it now.'],
    ['nobody','because no route qualified','No route qualified for this job.'],['no-space','for space on a computer','The computers that could take it have no space left.'],
    ['no-sign-in','for you to sign in','An agent that could take it is signed out.'],
    ['other-ways','for the permissions they began with','It began with other permissions'],
    ['not-here','for the other computer','What its check needs is only on the other computer, so it goes on there.'],
    ['gone','for a file of their plan','A file of its plan is gone or damaged.'],
    ['behind','for other jobs to pass','It starts once next and later have passed.'],['two-ways','for changes that go together','The changes of next and later do not go together in a.txt.'],
    ['cut-off','since the queue stopped in the middle','The queue stopped in the middle.']]){
    await expect(page.getByRole('table',{name:'Waiting '+on,exact:true}).getByRole('row').filter({hasText:id})).toHaveAttribute('title',new RegExp('^'+why))
  }
  // Nothing to explain: the word for its state says it all.
  for(const id of ['no-luck','done'])await expect(row(id).locator('small')).toHaveCount(0)
  // One that an earlier pool left behind waits for a person as well.
  await page.getByRole('button',{name:/^Review/}).click()
  await expect(rows).toHaveText([/odd-check/,/left/])
  await expect(page.getByRole('button',{name:/^Review/})).toHaveText('Review'+2)
  await page.getByRole('button',{name:/^All/}).click()
  await expect(row('old')).toHaveCount(0)
  await page.getByLabel('Earlier jobs').check()
  await expect(row('old')).toHaveCount(1)
  // The sheet also says what to do, and offers it.
  const sheet=page.getByRole('dialog')
  for(const [id,then,...offers] of [['next','It starts when you run the queue.','Cancel job','Run queue'],['no-room','It goes on when you run the queue.','Cancel job','Run queue'],
    ['odd-check','Repair it, then try again.','Try again','Cancel job'],['left','Cancel it, and approve it again if you still want it.','Cancel job'],
    ['no-luck','Read its trace, then add it again with a clearer goal or a larger budget.']]){
    await row(id).getByRole('button').click()
    await expect(sheet.locator('.hint')).toContainText(then)
    await expect(sheet.locator('.modalActions .btn')).toHaveText([...offers.filter(o=>o!=='Run queue'),'Close',...offers.filter(o=>o==='Run queue')])
    await page.keyboard.press('Escape')
  }
  await row('odd-check').getByRole('button').click()
  await expect(sheet).toContainText('What brokecould not start command ./gradlew')
  await page.keyboard.press('Escape')
  // Between two shifts of a queue that goes on, nobody has to run it.
  queue.kept={error:null}
  await button(page,'Refresh usage and probes').click()
  await row('next').getByRole('button').click()
  await expect(sheet.locator('.hint')).toContainText('It waits for its turn.')
  await expect(sheet.locator('.modalActions .btn')).toHaveText(['Cancel job','Close'])
  await page.keyboard.press('Escape')
  // One that is over needs no advice. Why its agent got it stands with the rest about the job.
  await row('done').getByRole('button').click()
  await expect(sheet).toContainText('Why this agentOnly local can start this job now.')
  await expect(sheet.locator('.hint')).toHaveCount(0)
  await page.keyboard.press('Escape')
  // Nobody got this one, so there is no agent to explain.
  await row('nobody').getByRole('button').click()
  await expect(sheet).toContainText('Budget')
  await expect(sheet).not.toContainText('Why this agent')
  await page.keyboard.press('Escape')
  await page.getByLabel('Earlier jobs').uncheck()
  queue.jobs=[job('old','verified',{pool_sha256:'9'.repeat(64)})]
  await button(page,'Refresh usage and probes').click()
  await expect(page.getByText('Nothing since the pool changed')).toBeVisible()
  await button(page,'Show earlier jobs').click()
  await expect(row('old')).toHaveCount(1)
  // A narrow page, such as with larger text, leaves out what the sheet has and needs no sideways scroll.
  await page.setViewportSize({width:480,height:800})
  await expect(row('old').locator('td:visible')).toHaveText(['old','Verified',/ago|now/])
  expect(await page.locator('.tableWrap').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
})

test('inspecting a blocked job only reads status and keeps the last reason when a read fails',async({page,fixture})=>{
  const {snapshot:s,calls}=fixture
  const why='Input too large on every considered route: writer minimum request 210 bytes, largest rejected limit 200 bytes. Split into smaller jobs with the same checks.'
  s.queue.jobs=[{id:'waiting-job',run:'q-waiting-job',priority:0,status:'blocked',action:null,writer:null,handoffs:0,units:0,
    submitted_ns:0,updated_at:s.as_of,pending:false,binding:null,candidate_sha256:null,evidence_recorded:false,learned:false,reason:'no_eligible_route',why,pool_sha256:pool}]
  s.queue.counts=s.queue.all_counts={blocked:1}
  await page.goto('/')
  const waits=page.getByRole('region',{name:'Waiting',exact:true})
  await expect(waits).toContainText('1 route eligible before mission checks')
  await waits.getByRole('button',{name:/Show 1 job/}).click()
  await button(waits,'waiting-job').click()
  const sheet=page.getByRole('dialog'),refresh=button(sheet,'Refresh job status')
  fixture.readLost=true
  await refresh.click()
  await expect(sheet).toContainText('Last reading only. Current status unknown.')
  await expect(sheet).toContainText('210 bytes')
  await expect(sheet).not.toContainText('Private synthetic read failure')
  fixture.readLost=false
  s.queue.jobs[0].why=null
  await refresh.click()
  await expect(sheet).toContainText('The specific reason is unknown.')
  await expect(sheet).not.toContainText(/210 bytes|Current status unknown/)
  // Include the usual background reads. No live probe, approval or write is needed.
  expect(calls.filter(c=>c.op==='snapshot'||c.op==='compute'?c.refresh:c.op==='outside'?c.on!==undefined:
    !['bootstrap','history','describe','notes'].includes(c.op))).toEqual([])
})

test('a failed passive ledger read labels cached work as not current until a successful read',async({page,fixture})=>{
  const {snapshot:s,snapshot:{queue}}=fixture
  queue.consumer_active=true
  queue.counts={running:1}
  queue.all_counts={running:1}
  queue.jobs=[{id:'still-here',run:'q-still-here',priority:0,status:'running',action:null,writer:'codex',handoffs:0,units:0,
    submitted_ns:0,updated_at:s.as_of,pending:false,binding:null,candidate_sha256:null,evidence_recorded:false,learned:false,reason:null,pool_sha256:pool}]
  await page.clock.install()
  await page.goto('/')
  await expect.poll(()=>fixture.calls.some(c=>c.op==='activity'&&c.minutes===1)).toBe(true)
  await visit(page,'Work queue')
  const status=page.locator('.systemState'),badge=button(page,'Live').locator('.badge')
  const job=page.getByRole('table',{name:'Working now',exact:true}).getByRole('button',{name:'still-here',exact:true})
  await expect(status).toHaveText('Working')
  await expect(badge).toHaveText('1 at work')
  await expect(status.locator('.dot')).toHaveClass('dot good')
  await expect(job).toBeVisible()
  fixture.readLost=true
  await soon(page,expect=>expect(status).toContainText('Ledger read unavailable, last read'))
  await expect(badge).toHaveCount(0)
  await expect(status.locator('.dot')).toHaveClass('dot warn')
  await expect(status).not.toContainText('Working')
  await expect(status).not.toContainText('Private synthetic read failure')
  await expect(status).toHaveAttribute('title',/^Last successful ledger read /)
  await expect(job).toBeVisible()
  const reads=()=>fixture.calls.filter(c=>c.op==='snapshot'&&!c.refresh).length
  const before=reads()
  await soon(page,async expect=>{expect(reads()).toBeGreaterThan(before)})
  await expect(status).toContainText('Ledger read unavailable, last read')
  fixture.readLost=false
  s.as_of=Math.floor(await page.evaluate(()=>Date.now())/1000)
  await soon(page,expect=>expect(status).toHaveText('Working'))
  await expect(badge).toHaveText('1 at work')
  await expect(status.locator('.dot')).toHaveClass('dot good')
  await expect(job).toBeVisible()
  expect(fixture.calls.filter(c=>c.op==='restart'||c.op==='work'||c.op==='updateItself')).toEqual([])
})

test('an unreadable first ledger has no cached work status',async({page,fixture})=>{
  fixture.readLost=true
  await page.goto('/')
  await expect(page.getByRole('heading',{name:'Open a working pool',exact:true})).toBeVisible()
  await expect(page.locator('.systemState')).toHaveCount(0)
})

test('a start from the app names an agent that it leaves out because its calls can cost money',async({page,fixture})=>{
  const [worker]=Object.values(fixture.snapshot.workers)
  Object.assign(worker,{state:'blocked',blocked:'requires --allow api'})
  await page.goto('/')
  await visit(page,'Work queue')
  await button(page,'Run queue').click()
  await expect(page.getByRole('dialog',{name:'Run queue'})).toContainText(
    'can cost money, so this start leaves it out. In a terminal, spool queue work --all-in --allow api --live does not.')
})

test('queue parallelism defaults to automatic and keeps a selected numerical limit',async({page,fixture})=>{
  await page.goto('/')
  await visit(page,'Work queue')
  await button(page,'Run queue').click()
  const jobs=page.getByRole('dialog',{name:'Run queue'}).getByLabel('Jobs at a time')
  await expect(jobs).toHaveValue('auto')
  await jobs.selectOption('8')
  await button(page,'Start queue').click()
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='work')).toEqual([{op:'work',jobs:8,seconds:0,keep:false}])
  fixture.snapshot.queue.consumer_active=false
  await page.reload()
  await visit(page,'Work queue')
  await button(page,'Run queue').click()
  await expect(jobs).toHaveValue('8')
  await jobs.selectOption('auto')
  await button(page,'Start queue').click()
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='work')).toEqual([{op:'work',jobs:8,seconds:0,keep:false},{op:'work',seconds:0,keep:false}])
})

test('denied parallelism preference storage never prevents either way of starting the queue',async({page,fixture})=>{
  await page.addInitScript(()=>{
    const {getItem,setItem,removeItem}=Storage.prototype
    const deny=(key:string)=>{if(key.startsWith('queueJobs:'))throw new DOMException('Storage denied','SecurityError')}
    Storage.prototype.getItem=function(key){deny(key);return getItem.call(this,key)}
    Storage.prototype.setItem=function(key,value){deny(key);setItem.call(this,key,value)}
    Storage.prototype.removeItem=function(key){deny(key);removeItem.call(this,key)}
  })
  await page.goto('/')
  await visit(page,'Work queue')
  await button(page,'Run queue').click()
  const jobs=page.getByRole('dialog',{name:'Run queue'}).getByLabel('Jobs at a time')
  await expect(jobs).toHaveValue('auto')
  await jobs.selectOption('8')
  await button(page,'Start queue').click()
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='work')).toEqual([{op:'work',jobs:8,seconds:0,keep:false}])
  fixture.snapshot.queue.consumer_active=false
  await page.reload()
  await visit(page,'Work queue')
  await button(page,'Run queue').click()
  await expect(jobs).toHaveValue('auto')
  await button(page,'Start queue').click()
  await expect.poll(()=>fixture.calls.filter(c=>c.op==='work')).toEqual([{op:'work',jobs:8,seconds:0,keep:false},{op:'work',seconds:0,keep:false}])
})

test('the queue can go on until somebody stops it',async({page,fixture})=>{
  const {queue}=fixture.snapshot,sheet=page.getByRole('dialog')
  await page.goto('/')
  await visit(page,'Work queue')
  await button(page,'Run queue').click()
  await expect(sheet).not.toContainText('after a restart')
  await sheet.getByLabel('Accept work').selectOption('Until I stop it')
  await expect(sheet).toContainText('The queue goes on while Spool is closed, and after a restart once you sign in. All that time this computer stays awake.')
  await shot(page,'queue-for-good')
  await button(page,'Start queue').click()
  await expect(page.locator('.systemState')).toHaveText('Listening')
  expect(fixture.calls.filter(c=>c.op==='work')).toEqual([{op:'work',seconds:0,keep:true}])
  // Between two shifts nothing runs, but the next one is about to begin.
  queue.consumer_active=false
  queue.units=1
  await button(page,'Refresh usage and probes').click()
  await expect(page.getByText('The queue waits for a job, and runs until you stop it.')).toBeVisible()
  await expect(page.locator('.systemState')).toHaveText('Listening')
  await shot(page,'queue-between-shifts')
  // One that cannot do its work says so. What failed before a shift that runs is over.
  queue.kept={error:'No space left.'}
  await button(page,'Refresh usage and probes').click()
  await expect(page.locator('.intro p')).toHaveText(['The queue failed','Spool keeps trying until you stop it: No space left.'])
  await expect(page.locator('.systemState')).toHaveText('Failing')
  await shot(page,'queue-fails')
  // Two computers can share a queue, and only one of them works.
  queue.kept={error:null,waits:'The laptop works. This computer goes on once it is quiet.'}
  await button(page,'Refresh usage and probes').click()
  await expect(page.locator('.intro p')).toHaveText(['Another computer has the queue','The laptop works. This computer goes on once it is quiet.'])
  await expect(page.locator('.systemState')).toHaveText('Elsewhere')
  queue.consumer_active=true
  await button(page,'Refresh usage and probes').click()
  await expect(page.locator('.systemState')).toHaveText('Listening')
  queue.consumer_active=false
  // It keeps the access that it started with.
  await page.getByRole('button',{name:/^Spending mode/}).click()
  await expect(page.getByRole('group',{name:'Spending mode'})).toContainText('Stop the queue before switching to or from local only.')
  await expect(page.getByRole('button',{name:/^Local only/})).toBeDisabled()
  await button(page,'More settings').click()
  for(const name of [/^Trust this pool/,/^All-in mode/])await expect(sheet.getByRole('checkbox',{name})).toBeDisabled()
  await expect(sheet.getByRole('checkbox',{name:/^Keep readings current/})).toBeEnabled()
  await page.keyboard.press('Escape')
  await button(page,'Stop').click()
  await expect(sheet).toContainText('Then it stays off, also after a restart, until you start it again.')
  await sheet.getByText('Finish the jobs at work').click()
  await expect(page.locator('.intro p')).toHaveText(['The queue is not running','No job waits.'])
  expect(fixture.calls.filter(c=>c.op==='control')).toEqual([{op:'control',action:'drain'}])
  await expect(button(page,'Run queue')).toBeVisible()
})

test('maintenance separates a queue hold receipt from the last completed run',async({page,fixture})=>{
  const s=fixture.snapshot
  fixture.workspace.maintenance=approval
  s.queue.hold={reason:'update',until:s.as_of+300}
  await page.clock.install()
  await page.goto('/')
  await visit(page,'Updates')
  const schedule=page.getByLabel('Automatic maintenance')
  const receipt=schedule.getByLabel('Queue update hold')
  await expect(schedule.getByText('Last completed run',{exact:true})).toBeVisible()
  await expect(schedule.getByText('None recorded',{exact:true})).toBeVisible()
  await expect(receipt).toContainText('Queue reports an update hold. New work waits.')
  await expect(receipt).toContainText('Reported deadline:')
  await expect(receipt).toContainText('does not establish which maintenance step is running')
  await expect(button(schedule,'Run maintenance')).toBeEnabled()
  // The rest of the desktop stops treating the queue as current after 30s.
  await page.clock.fastForward(31000)
  await expect(receipt).toContainText('Last queue reading reported an update hold. Current hold status is unknown.')
  await expect(receipt).not.toContainText('New work waits.')
  await expect(receipt).toContainText('Reported deadline:')
  s.as_of=Math.floor(await page.evaluate(()=>Date.now())/1000)
  await soon(page,expect=>expect(receipt).toContainText('Queue reports an update hold. New work waits.'))
  fixture.readLost=true
  await soon(page,expect=>expect(receipt).toContainText('Last queue reading reported an update hold. Current hold status is unknown.'))
  fixture.readLost=false
  s.as_of=Math.floor(await page.evaluate(()=>Date.now())/1000)
  s.queue.hold={reason:'update',until:s.as_of-1}
  await soon(page,expect=>expect(receipt).toContainText('Last reported update hold deadline has passed. Current hold status is unknown.'))
  delete s.queue.hold
  s.as_of=Math.floor(await page.evaluate(()=>Date.now())/1000)
  await soon(page,expect=>expect(receipt).toContainText('No update hold in the last queue reading.'))
  await expect(receipt).not.toContainText('Reported deadline:')
  // Cached, successful-looking readings still age instead of promising that no hold exists.
  await page.clock.fastForward(31000)
  await expect(receipt).toContainText('Last queue reading reported no update hold. Current hold status is unknown.')
  await expect(receipt).not.toContainText('No update hold in the last queue reading.')
  await page.clock.fastForward(40000)
  await expect(receipt).toContainText('Last queue reading reported no update hold. Current hold status is unknown.')
  // A malformed deadline does not supply a historical or current hold claim.
  s.as_of=Math.floor(await page.evaluate(()=>Date.now())/1000)
  s.queue.hold={reason:'update',until:0}
  await soon(page,expect=>expect(receipt).toContainText('Queue update hold status unavailable.'))
  await expect(receipt).not.toContainText('Reported deadline:')
  expect(fixture.calls.filter(c=>c.op==='maintain'||c.op==='maintenance'||c.op==='restart'||c.op==='work'||c.op==='updateItself')).toEqual([])
})

test('a maintenance receipt tells what was freed, and an older one does not guess',async({page,fixture})=>{
  fixture.policy!.cleanup=true
  const at=fixture.snapshot.as_of
  fixture.last={at,retry:false,releases:null,updates:{},storage:{
    local:{freed_bytes:gb,busy:false,complete:true,observed_at:at,refused_count:0},
    studio:{freed_bytes:0,busy:false,complete:true,observed_at:at,refused_count:0},
    lab:{scan_failed:true},
    pending:{freed_bytes:0,busy:false,complete:false,observed_at:at,refused_count:0},
    partial:{freed_bytes:gb,busy:false,complete:false,observed_at:at,refused_count:0},
    refused:{freed_bytes:0,busy:false,complete:true,observed_at:at,refused_count:1},
    busy:{freed_bytes:0,busy:true,complete:false,observed_at:at,refused_count:0},
    old:{freed_bytes:0,busy:false},
    earlier:{state:'applied',reclaimed_bytes:gb}
  }}
  await page.goto('/')
  await visit(page,'Updates')
  await page.getByText(/Last run, 9 results/).click()
  for(const text of ['1 GiB freed','Nothing freed','Cleaning unavailable',
    'Incomplete scan; Nothing freed','Incomplete scan; 1 GiB freed','Nothing freed; 1 root not searched',
    'Another cleaning was at work','Scan coverage unknown; Nothing freed',
    'Scan coverage unknown; Freed bytes unknown'])await expect(page.getByText(text,{exact:true})).toBeVisible()
})

test('untrusted factories cannot inspect, qualify, maintain or clean machines',async({page,fixture})=>{
  fixture.workspace.access.trusted=false
  fixture.workspace.access.allIn=false
  fixture.snapshot.all_in=false
  await page.goto('/')
  for(const name of ['Updates','Compute']){
    await visit(page,name)
    await expect(page.getByRole('heading',{name,level:1})).toBeVisible()
    await expect(page.getByRole('main').getByRole('button',{name:'Review access'})).toBeVisible()
  }
  expect(fixture.calls.filter(c=>!['bootstrap','catalog','snapshot','outside'].includes(c.op))).toEqual([])
})
