import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { calm, demo } from './demo'
import type { AccessReport } from '../src/AccessMatrix'
import type { Operation, Setup, Snapshot, StarterProvider } from '../src/types'

type PeerRequest=Extract<Operation,{op:'peerSetup'}>

function machines(now:number,hash:string):AccessReport{
  const signed=(ok:boolean,...workers:string[])=>({state:ok?'signed_in':'signed_out',evidence:'status',workers} as const)
  const unsupported={state:'unknown',evidence:'unsupported',workers:[] as string[]} as const
  const missing={state:'missing',evidence:'missing',workers:[] as string[]} as const
  return {version:1,pool_sha256:hash,as_of:now,machines:{
    local:{scan_failed:false,fresh:true,observed_at:now-30,platform:'macos',
      providers:{codex:signed(true,'codex'),claude:signed(false),devin:signed(false),agy:unsupported,grok:unsupported,gemini:missing}},
    Cedar:{scan_failed:false,fresh:true,observed_at:now-120,platform:'macos',
      providers:{codex:signed(false),claude:signed(true),devin:signed(true,'devin-cedar','unlisted','peer-mismatch'),
        agy:unsupported,grok:missing,gemini:unsupported}},
    Studio:{scan_failed:false,fresh:true,observed_at:now-80,platform:'macos',
      providers:{codex:signed(true),claude:signed(true),devin:signed(true,'devin-studio'),agy:missing,grok:unsupported,gemini:missing}},
  }}
}

async function signs(page:Page,allIn=true,trusted=true,starter?:StarterProvider){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:allIn,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const worker=(peer:string|null)=>{
    const funding={free_slots:1,funded:7,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}
    return {billing:'subscription',remote:!!peer,group:'test',windows:[],state:'ready' as const,peer,
      blocked:null,probe:true,model:null,capabilities:[],units:3,context_bytes:16_384,
      slot_limit:1,observation:null,funding}
  }
  snapshot.workers={codex:worker(null),'devin-cedar':worker('Cedar'),'devin-studio':worker('Studio'),'peer-mismatch':worker(null)}
  snapshot.actions.review={readers:[],writer:'devin-cedar'}
  const report=machines(now,hash)
  if(starter){
    snapshot.workers={}
    snapshot.actions={}
    report.machines.local.providers[starter]={state:'signed_in',evidence:'status',workers:[]}
  }
  const creation:{setup?:Setup;failed?:boolean}={}
  const peer:{reply?:(request:PeerRequest)=>unknown}={}
  const calls:Operation[]=[]
  const errors:string[]=[]
  const clipboard={blocked:false,copies:[] as string[]}
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('accessClipboard',(text:string)=>{
    if(clipboard.blocked)throw Error('Clipboard denied')
    clipboard.copies.push(text)
  })
  await page.exposeFunction('accessFixture',(frame:{token:string;request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted,allIn,autoRefresh:false}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(frame.token!==token&&(!creation.setup||frame.token!==creation.setup.workspace.token))errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op==='models')return {work:[]}
    if(r.op==='compute')return {version:1,as_of:now,pool_sha256:hash,machines:{}}
    calls.push(r)
    if(r.op==='integrations')return {version:1,pool_sha256:hash,as_of:now,machines:{},routes:{}}
    if(r.op==='accessReport'){
      if(creation.failed)throw Error('Check failed')
      return report
    }
    if(r.op==='peerSetup'&&peer.reply)return peer.reply(r)
    if(r.op==='create')return creation.setup??null
    if(r.op==='firstMission')return null
    errors.push(r.op);return null
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {accessFixture:(frame:unknown)=>Promise<unknown>; accessClipboard:(text:string)=>Promise<void>}
    Object.defineProperty(navigator,'clipboard',{value:{writeText:shell.accessClipboard}})
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.accessFixture(frame)
    }}})
  })
  await page.goto('/')
  await visit(page,'Connections')
  const view=page.locator('.connections')
  const details=view.getByRole('region',{name:'Sign-in details'})
  const button=(name:string)=>view.getByRole('button',{name,exact:true})
  if(trusted){
    await page.getByRole('button',{name:'Sign-ins',exact:true}).click()
    await expect(view.getByRole('table')).toBeVisible()
    expect(calls).toEqual([{op:'integrations',refresh:false},{op:'accessReport',refresh:false}])
  }
  return {report,calls,errors,view,button,details,clipboard,creation,snapshot,peer}
}

test('compare CLI status and inspect only workers bound to a matching signed-in host',async({page})=>{
  const {calls,errors,view,button,details}=await signs(page)
  await expect(page.getByRole('button',{name:'Check tools'})).toHaveCount(0)
  await expect(view.getByRole('rowheader')).toHaveCount(6)
  await expect(button('Check sign-ins')).toHaveAttribute('title',/Antigravity may contact Google/)
  await expect(details).toContainText('codex login status')
  const [service,workers]=await details.getByRole('heading').evaluateAll(all=>all.map(e=>e.getBoundingClientRect()).map(r=>(r.top+r.bottom)/2))
  expect(Math.abs(service-workers)).toBeLessThan(1)
  await expect(details.getByRole('button',{name:/Create factory/})).toHaveCount(0)
  await button('Claude Code, This computer, Signed out').click()
  await expect(details).toContainText('claude auth status')
  await button('Grok Build, This computer, Unknown').click()
  await expect(details).toContainText('cannot tell whether it is signed in')
  await expect(details.locator('code')).toHaveCount(0)
  await button('Devin, This computer, Signed out').click()
  await expect(details).toContainText('devin auth status')
  await expect(details).toContainText('Already signed in on Cedar')
  await expect(button('Sign-in steps')).toHaveAttribute('aria-expanded','false')
  await expect(details).not.toContainText('unlisted')
  await expect(details).not.toContainText('peer-mismatch')
  await expect(button('Inspect devin-studio on Studio')).toBeVisible()
  await button('Inspect devin-cedar on Cedar').click()
  const dialog=page.getByRole('dialog')
  await expect(dialog).toContainText('Devin Cedar')
  await expect(dialog).toContainText('review')
  await dialog.press('Escape')
  expect(calls).toHaveLength(2)
  expect(errors).toEqual([])
})

test('a sign-in that ends within a week says when, and still counts until then',async({page})=>{
  const {report,errors,view,button,details}=await signs(page)
  const tool=(state:'signed_in'|'signed_out',days?:number)=>({state,evidence:'status' as const,workers:['codex'],
    ...days===undefined?{}:{ends_at:report.as_of+days*86400}})
  Object.assign(report.machines.local.providers,{claude:tool('signed_in',3),codex:tool('signed_in',8),grok:tool('signed_out')})
  await button('Check sign-ins').click()
  const day=await page.evaluate(at=>new Date(at*1000).toLocaleDateString([],{month:'short',day:'numeric'}),report.as_of+3*86400)
  await button('Claude Code, This computer, Ends '+day).click()
  await expect(details).toContainText('can end from '+day+' on. Sign in again before that.')
  await expect(button('Inspect codex on This computer')).toBeVisible()
  await expect(details).not.toContainText('Already signed in')
  await button('Sign-in steps').click()
  await expect(details.locator('.amCommand code')).toHaveText('claude auth login')
  await expect(button('Codex, This computer, Signed in')).toBeVisible()
  await button('Grok Build, This computer, Signed out').click()
  await expect(details).toContainText('Asked with grok models')
  report.machines.local.providers.claude.ends_at=report.as_of-60
  await button('Check sign-ins').click()
  await button('Claude Code, This computer, Ends soon').click()
  await expect(details).toContainText('can end at any time now')
  await expect(view).not.toContainText('Invalid Date')
  expect(errors).toEqual([])
})

test('a further account of a tool has a row and agents of its own, and never the command of the first one',async({page})=>{
  const {report,errors,view,button,details}=await signs(page)
  const local=report.machines.local.providers,own='Codex (codex), This computer, '
  // Its only agent here has a settings folder of its own, so it stands for an account of its own.
  Object.assign(local,{codex:{...local.codex,workers:[]},'codex:codex':{state:'signed_out',evidence:'status',workers:['codex']}})
  await button('Check sign-ins').click()
  await expect(view.getByRole('rowheader')).toHaveCount(7)
  await button(own+'Signed out').click()
  await expect(details).toContainText('Codex (codex) on this computer')
  await expect(button('Sign-in steps')).toHaveCount(0)
  await details.getByRole('button',{name:'Open Codex to sign in'}).click()
  const dialog=page.getByRole('dialog')
  await expect(dialog).toContainText('Codex')
  await dialog.press('Escape')
  await expect(dialog).toHaveCount(0)
  local['codex:codex'].state='signed_in'
  await button('Check sign-ins').click()
  await button(own+'Signed in').click()
  await expect(button('Inspect codex on This computer')).toBeVisible()
  await expect(details.getByRole('button',{name:/Create factory/})).toHaveCount(0)
  await button('Codex, This computer, Signed in').click()
  await expect(button('Inspect codex on This computer')).toHaveCount(0)
  await button('Codex (codex), Cedar, Not used').click()
  await expect(details).toContainText('No agent on this computer uses this account.')
  await expect(button('Sign-in steps')).toHaveCount(0)
  expect(errors).toEqual([])
})

test('an agent with an account of its own signs in to that one and not to the first again',async({page})=>{
  const {snapshot}=calm,out={...snapshot.workers.codex,blocked:null,signed_out:true}
  const entry=(id:string)=>({id,kind:'signin',ask:'Sign in to Codex on this computer.',why:'This is '+id+'.',provider:'codex',host:'local',waiting:0,
    answers:[{id:'signin',label:'Sign in',run:['access'],away:false}]})
  const workers={...snapshot.workers,codex:out,'codex-work':{...out,sign_in:'codex-work'}}
  const says:Record<string,unknown>={snapshot:{...snapshot,workers,inbox:{...snapshot.inbox,entries:[entry('signin-codex-local'),entry('signin-codex-codex-work-local')]}}}
  await demo(page,says)
  await visit(page,'codex-work')
  const sheet=page.getByRole('dialog')
  await expect(sheet).toContainText('This is signin-codex-codex-work-local.')
  await expect(sheet).not.toContainText('This is signin-codex-local.')
  // Where Spool can open no terminal, a person types the command.
  says.snapshot={...snapshot,workers,inbox:{...snapshot.inbox,entries:[]}}
  await expect(sheet.locator('.hint code')).toHaveText('spool access --sign-in codex-work',{timeout:15_000})
})

test('failed, stale and ambiguous data do not qualify a route even if a cached worker says signed in',async({page})=>{
  const {report,calls,errors,button,details,view}=await signs(page)
  await button('Devin, This computer, Signed out').click()
  report.machines.Cedar.scan_failed=true
  report.machines.Studio.observed_at=report.as_of-900
  report.machines.local.providers.devin={state:'signed_in',evidence:'unavailable',workers:['codex']}
  Object.assign(report.machines.local.providers.devin,{account:'private-identity-fixture'})
  await button('Check sign-ins').click()
  await expect(button('Devin, This computer, Unknown')).toBeVisible()
  await expect(button('Devin, Cedar, Check failed')).toBeVisible()
  await expect(button('Devin, Studio, Too old')).toBeVisible()
  await expect(details.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
  await expect(details).not.toContainText('Already signed in')
  await expect(details.locator('code')).toHaveCount(0)
  await expect(view).not.toContainText('private-identity-fixture')
  expect(calls.at(-1)).toEqual({op:'accessReport',refresh:true})
  expect(errors).toEqual([])
})

test('local-only sessions hide peer readings and workers even if peer metadata arrives',async({page})=>{
  const {view,button,details,errors}=await signs(page,false)
  await expect(view.getByRole('columnheader')).toHaveCount(2)
  await expect(view.getByLabel('Other computer')).toHaveCount(0)
  await button('Devin, This computer, Signed out').click()
  await expect(details.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
  await expect(details).toContainText('devin auth login')
  await expect(view).not.toContainText('Studio')
  await expect(view).not.toContainText('Cedar')
  await expect(view).toContainText('Without all-in, only this computer is asked')
  expect(errors).toEqual([])
})

test('narrow screens can page to the selected service on a different host',async({page})=>{
  await page.setViewportSize({width:730,height:600})
  const {view,button,report,details,errors}=await signs(page)
  for(let i=0;i<32;i++)report.machines['worker-'+i]=report.machines.Studio
  await button('Check sign-ins').click()
  await button('Claude Code, This computer, Signed out').click()
  await button('Next computers').click()
  await expect(button('Previous computers')).toBeEnabled()
  await view.getByLabel('Show computer').selectOption('Studio')
  await expect(details).toContainText('Claude Code on Studio')
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('an untrusted pool never requests an inventory or a status check',async({page})=>{
  const {view,calls,errors}=await signs(page,true,false)
  await expect(page.getByText('Spool shows this once you trust the factory.')).toBeVisible()
  await expect(view).toHaveCount(0)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('copy only the provider command for the selected host and keep interactive steps separate',async({page})=>{
  const {report,calls,errors,button,details,clipboard}=await signs(page)
  const local=report.machines.local.providers
  const peer=report.machines.Cedar.providers
  const providers=[
    ['codex','Codex','codex login','codex login --device-auth'],
    ['claude','Claude Code','claude auth login','claude auth login'],
    ['devin','Devin','devin auth login','devin auth login'],
    ['agy','Antigravity','agy login','agy login --no-browser'],
    ['grok','Grok Build','grok login','grok login --device-auth'],
    ['gemini','Gemini CLI','gemini','gemini'],
  ]
  for(const [id] of providers){
    local[id]=peer[id]=['gemini','grok'].includes(id)?
      {state:'unknown',evidence:'unsupported',workers:[]}:
      {state:'signed_out',evidence:'status',workers:[]}
  }
  await button('Check sign-ins').click()
  await expect(button('Codex, This computer, Signed out')).toBeVisible()
  const expected:string[]=[]
  for(const [id,label,onComputer,onPeer] of providers){
    for(const [host,command] of [['This computer',onComputer],['Cedar',onPeer]]){
      const unverified=['gemini','grok'].includes(id)
      await button(label+', '+host+', '+(unverified?'Unknown':'Signed out')).click()
      await expect(details).toContainText(label+' on '+(host==='Cedar'?host:'this computer'))
      if(unverified)await expect(details).toContainText('Check with the provider.')
      if(id==='agy')await expect(details).toContainText('Asked with agy login --status')
      const steps=button('Sign-in steps')
      if(await steps.getAttribute('aria-expanded')==='false')await steps.click()
      await expect(details).toContainText('Run in a terminal on '+(host==='Cedar'?host:'this computer'))
      await expect(details.locator('.amCommand code')).toHaveText(command)
      if(id==='gemini')await expect(details).toContainText('Then enter /auth inside Gemini CLI')
      await button('Copy command').click()
      await expect(button('Copied')).toBeVisible()
      expected.push(command)
      expect(clipboard.copies).toEqual(expected)
    }
  }
  expect(calls).toEqual([{op:'integrations',refresh:false},{op:'accessReport',refresh:false},{op:'accessReport',refresh:true}])
  expect(errors).toEqual([])
})

test('an existing worker is separate from remote sign-in and copy failure leaves a selectable command',async({page})=>{
  await page.setViewportSize({width:730,height:665})
  const {button,calls,details,clipboard,errors}=await signs(page)
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  await button('Codex, Cedar, Signed out').click()
  await expect(details).toContainText('Codex on Cedar')
  await expect(details).toContainText('Already signed in on this computer')
  await expect(button('Inspect codex on This computer')).toBeVisible()
  await expect(button('Copy command')).toHaveCount(0)
  await button('Sign-in steps').click()
  await expect(details).toContainText('Run in a terminal on Cedar.')
  clipboard.blocked=true
  await button('Copy command').click()
  await expect(details.getByRole('alert')).toContainText('copy it yourself')
  expect(await page.evaluate(()=>window.getSelection()?.toString())).toBe('codex login --device-auth')
  expect(clipboard.copies).toEqual([])
  expect(await details.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  clipboard.blocked=false
  await button('Copy command').click()
  await expect(details.getByRole('alert')).toHaveCount(0)
  expect(clipboard.copies).toEqual(['codex login --device-auth'])
  await button('Codex, This computer, Signed in').click()
  await expect(details).not.toContainText('device-auth')
  await expect(details.getByRole('button',{name:'Copied'})).toHaveCount(0)
  expect(calls).toHaveLength(2)
  expect(errors).toEqual([])
})

test('presence-only tools cannot qualify a route and arbitrary report text never becomes a command',async({page})=>{
  const {report,button,details,view,errors,clipboard}=await signs(page)
  const peer=report.machines.Cedar
  peer.providers.gemini={state:'signed_in',evidence:'status',workers:['devin-cedar']}
  report.machines.local.providers.grok={state:'signed_in',evidence:'status',workers:[]}
  report.machines.local.providers.gemini={state:'signed_in',evidence:'status',workers:[]}
  Object.assign(peer.providers.gemini,{login:'private-instruction',account:'private-identity'})
  await button('Check sign-ins').click()
  await expect(button('Check sign-ins')).toBeEnabled()
  await button('Gemini CLI, Cedar, Unknown').click()
  await expect(details.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
  await expect(details).toContainText('Check with the provider.')
  await button('Sign-in steps').click()
  await button('Copy command').click()
  await expect(button('Copied')).toBeVisible()
  expect(clipboard.copies).toEqual(['gemini'])
  await expect(view).not.toContainText('private-')
  for(const name of ['Grok Build, This computer, Signed in','Gemini CLI, This computer, Unknown']){
    await button(name).click()
    await expect(details.getByRole('button',{name:/Create factory/})).toHaveCount(0)
  }
  await button('Gemini CLI, Studio, Not found').click()
  await expect(details).toContainText('Spool did not find it')
  await expect(button('Copy command')).toHaveCount(0)
  expect(errors).toEqual([])
})

for(const [id,label,profile] of [
  ['codex','Codex','codex'],['claude','Claude Code','claude-cli'],
  ['agy','Antigravity','agy'],['devin','Devin','devin-pro'],
] as const){
  test('local '+label+' sign-in can start separate tracking without granting worker access',async({page})=>{
    if(id==='agy')await page.setViewportSize({width:730,height:600})
    const {calls,errors,button}=await signs(page,true,true,id)
    await expect(page.getByLabel('Other computer')).toHaveCount(0)
    await button(label+', This computer, Signed in').click()
    await button('Create factory with '+label).click()
    const dialog=page.getByRole('dialog')
    await expect(dialog).toContainText('Your current factory and team stay as they are')
    await expect(dialog.getByLabel('New folder name')).toHaveValue(id+'-factory')
    await expect(dialog.getByRole('checkbox',{checked:true})).toHaveCount(1)
    await expect(dialog).toContainText('These agents may not work yet.')
    const allIn=dialog.getByRole('checkbox',{name:/^Let these agents work/})
    await dialog.getByRole('button',{name:'Let them work'}).click()
    await expect(allIn).toBeFocused()
    await expect(allIn).toBeInViewport()
    await expect(allIn).not.toBeChecked()
    expect(calls.some(r=>r.op==='create')).toBe(false)
    if(id==='devin'){
      await expect(dialog.getByLabel('Devin plan')).toHaveValue('')
      expect(await dialog.locator('form').evaluate(f=>(f as HTMLFormElement).checkValidity())).toBe(false)
      await dialog.getByLabel('Devin plan').selectOption(profile)
    }
    const choose=dialog.getByRole('button',{name:'Choose location'})
    await choose.click()
    await expect(choose).toBeEnabled()
    expect(calls.at(-1)).toMatchObject({op:'create',factory:{
      track:[profile],connect:[],model:'',allIn:false,anthropicModel:'',openaiModel:'',
    }})
    if(id==='codex'){
      await allIn.check()
      await choose.click()
      await expect(choose).toBeEnabled()
      expect(calls.at(-1)).toMatchObject({op:'create',factory:{track:['codex'],connect:['codex'],allIn:true}})
    }
    await dialog.press('Escape')
    await expect(button('Create factory with '+label)).toBeVisible()
    expect(calls.filter(r=>r.op!=='create')).toEqual([{op:'integrations',refresh:false},{op:'accessReport',refresh:false}])
    expect(errors).toEqual([])
  })
}

test('a suggested factory requires current local sign-in evidence without an existing worker',async({page})=>{
  const {report,calls,errors,button,details,creation}=await signs(page,true,true,'codex')
  const action=details.getByRole('button',{name:/Create factory/})
  // What needs somebody is open at first. The rest is one press away.
  await expect(details).toContainText('is not signed in')
  await button('Codex, This computer, Signed in').click()
  await expect(action).toBeVisible()
  await button('Codex, Studio, Signed in').click()
  await expect(action).toHaveCount(0)
  await button('Codex, This computer, Signed in').click()
  const local=report.machines.local
  const refresh=async()=>{
    await button('Check sign-ins').click()
    await expect(button('Check sign-ins')).toBeEnabled()
  }
  local.observed_at=report.as_of-900
  await refresh()
  await expect(action).toHaveCount(0)
  local.observed_at=report.as_of
  local.scan_failed=true
  await refresh()
  await expect(action).toHaveCount(0)
  local.scan_failed=false
  local.providers.codex.workers=['already-bound']
  await refresh()
  await expect(action).toHaveCount(0)
  local.providers.codex.workers=[]
  await refresh()
  await expect(action).toBeVisible()
  const current=report.pool_sha256
  report.pool_sha256='e'.repeat(64)
  await refresh()
  await expect(action).toHaveCount(0)
  report.pool_sha256=current
  await refresh()
  await expect(action).toBeVisible()
  creation.failed=true
  await refresh()
  await expect(action).toHaveCount(0)
  expect(calls.every(r=>r.op==='integrations'||r.op==='accessReport')).toBe(true)
  expect(errors).toEqual([])
})

for(const mode of ['empty','tracking','local'] as const){
  test('setup uses the engine worker list for factory mode '+mode,async({page})=>{
    const {creation,errors,calls,button}=await signs(page,false,true,'codex')
    creation.setup={
      workspace:{name:'New',file:'/fixture/new/pool.json',token:'d'.repeat(64),access:{
        trusted:true,allIn:false,autoRefresh:false,
      }},
      enabled:mode==='local'?['ollama']:[],tracking:mode!=='empty',
      steps:mode==='empty'?[]:[{id:'refresh',why:'Ask each one how much is left now',command:'spool usage --refresh',contacts:['codex']},
        {id:'install-claude',why:'Install what reads Claude’s usage',command:'npm ci',contacts:['npm']}],
    }
    const dialog=page.getByRole('dialog')
    await button('Codex, This computer, Signed in').click()
    await button('Create factory with Codex').click()
    if(mode==='empty')await dialog.getByRole('checkbox',{name:/^Codex /}).first().uncheck()
    if(mode==='local')await dialog.getByLabel('Model ID',{exact:true}).fill('test-model')
    await dialog.getByRole('button',{name:'Choose location'}).click()
    await expect(dialog).toContainText('/fixture/new/pool.json')
    for(const text of ['npm ci','Install what reads Claude’s usage','This is left to do in a terminal:'])
      await expect(dialog.getByText(text,{exact:true})).toHaveCount(mode==='empty'?0:1)
    // The app has a button for this one.
    await expect(dialog).not.toContainText('spool usage')
    const preview=dialog.getByRole('button',{name:'Preview first job'})
    if(mode==='local'){
      await expect(dialog).toContainText('Configured agentsOllama')
      await expect(dialog).toContainText('This setup has not confirmed that they can run yet.')
      await preview.click()
      await expect.poll(()=>calls.at(-1)?.op).toBe('firstMission')
    }else{
      await expect(preview).toHaveCount(0)
      await expect(dialog).toContainText('No agent may work yet'+(mode==='empty'?'You can keep notes':'Spool shows what is left of your plans.'))
      await dialog.getByRole('button',{name:mode==='empty'?'Create another factory':'View usage'}).click()
      if(mode==='empty')await expect(dialog.getByLabel('New folder name')).toHaveValue('my-factory')
      else await expect(page.getByRole('heading',{name:'Usage',exact:true}).first()).toBeVisible()
      expect(calls.some(r=>r.op==='firstMission')).toBe(false)
    }
    expect(errors).toEqual([])
  })
}

const bundleHash='c'.repeat(64),oldHash='d'.repeat(64),reviewHash='e'.repeat(64)
function peerReport(r:PeerRequest,status:string){
  return {version:1,host:r.host,pool_sha256:r.poolSha256,status,worker_sha256:bundleHash,
    workers:status==='custom'?[]:['devin-'+r.host.toLowerCase()],
    review_sha256:['missing','update'].includes(status)?reviewHash:null,
    installed_sha256:status==='update'||status==='unmanaged'?oldHash:
      ['current','installed','upgraded'].includes(status)?bundleHash:null,
    backup_sha256:status==='upgraded'?oldHash:null}
}

test('inspect one enabled SSH peer and explicitly request native installation confirmation',async({page})=>{
  const {calls,errors,view,button,report,peer,details}=await signs(page)
  const setup=view.getByRole('region',{name:'Agents on another computer'})
  const picker=setup.getByLabel('Other computer')
  const operations=()=>calls.filter(r=>r.op==='peerSetup')
  peer.reply=r=>peerReport(r,r.expect?'installed':'missing')
  await expect(button('Check file')).toBeDisabled()
  await expect(picker.locator('option')).toHaveText(['Choose a computer','Cedar','Studio'])
  await picker.selectOption('Cedar')
  await expect(details).toContainText('Codex on Cedar')
  await expect(button('Check file')).toBeEnabled()
  expect(operations()).toEqual([])
  const inspect={op:'peerSetup',poolSha256:report.pool_sha256,host:'Cedar'}
  await button('Check file').click()
  await expect(setup).toContainText('Not there yet on Cedar')
  await expect(setup).toContainText('~/spool-home/worker.py')
  await expect(setup).toContainText('devin-cedar')
  await expect(setup).toContainText(bundleHash)
  await expect(setup).toContainText(reviewHash)
  await expect(setup).toContainText('dialog of the system')
  await expect(setup).not.toContainText('.bak')
  if(process.env.SPOOL_TEST_SHOTS)await setup.screenshot({path:process.env.SPOOL_TEST_SHOTS+'/peer-install.png'})
  await button('Cancel').click()
  await expect(button('Continue to install')).toHaveCount(0)
  expect(operations()).toEqual([inspect])
  await button('Check file').click()
  await button('Continue to install').click()
  await expect(setup).toContainText('Installed on Cedar')
  await expect(setup).not.toContainText(reviewHash)
  await expect(button('Continue to install')).toHaveCount(0)
  expect(operations()).toEqual([inspect,inspect,{...inspect,expect:reviewHash}])
  expect(errors).toEqual([])
})

test('review a recognized Linux adapter update and verify the exact backup in narrow dark mode',async({page})=>{
  await page.setViewportSize({width:730,height:740})
  const {calls,errors,view,button,report,peer}=await signs(page)
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  report.machines.Cedar.platform='linux'
  report.machines.Studio.platform='windows'
  report.machines.Unlinked=report.machines.Cedar
  await button('Check sign-ins').click()
  const setup=view.getByRole('region',{name:'Agents on another computer'})
  await expect(setup.locator('option')).toHaveText(['Choose a computer','Cedar'])
  peer.reply=r=>peerReport(r,r.expect?'upgraded':'update')
  await button('Devin, Cedar, Signed in').click()
  await expect(setup.getByLabel('Other computer')).toHaveValue('Cedar')
  await button('Check file').click()
  await expect(setup).toContainText('Update ready on Cedar')
  await expect(setup).toContainText('~/spool-home/.worker-'+oldHash+'.bak')
  await expect(setup).toContainText('Copy it will keep')
  await expect(setup).toContainText(reviewHash)
  await expect(setup).toContainText(bundleHash)
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(await setup.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  if(process.env.SPOOL_TEST_SHOTS)await setup.screenshot({path:process.env.SPOOL_TEST_SHOTS+'/peer-update.png'})
  await button('Continue to update').click()
  await expect(setup).toContainText('Updated on Cedar')
  await expect(setup).toContainText('Copy it kept')
  await expect(setup).toContainText('~/spool-home/.worker-'+oldHash+'.bak')
  await expect(setup).not.toContainText(reviewHash)
  expect(calls.at(-1)).toEqual({op:'peerSetup',host:'Cedar',poolSha256:report.pool_sha256,expect:reviewHash})
  expect(errors).toEqual([])
})

test('custom, unmanaged, current, unsafe and mismatched inspections offer no write',async({page})=>{
  const {calls,errors,view,peer}=await signs(page)
  const setup=view.getByRole('region',{name:'Agents on another computer'})
  await setup.getByLabel('Other computer').selectOption('Studio')
  const inspect=()=>setup.getByRole('button',{name:/^Check/}).click()
  for(const [state,label] of [['custom','Set up by hand'],['current','Up to date'],['unmanaged','Unknown file'],
    ['unavailable','No answer'],['unsafe','Not safe to write']]){
    peer.reply=r=>peerReport(r,state)
    await inspect()
    await expect(setup).toContainText(label)
    await expect(setup.getByRole('button',{name:/Continue/})).toHaveCount(0)
  }
  for(const invalid of [{host:'Cedar'},{pool_sha256:'a'.repeat(64)},{workers:['devin-cedar']},{review_sha256:null},
    {installed_sha256:bundleHash},{backup_sha256:oldHash},{status:'private-diagnostic'},{worker_sha256:'private-text'},{extra:'private-report'}]){
    peer.reply=r=>({...peerReport(r,'missing'),...invalid})
    await inspect()
    await expect(setup.getByRole('alert')).toContainText('could not be verified')
    await expect(setup.getByRole('button',{name:/Continue/})).toHaveCount(0)
    await expect(setup).not.toContainText('private-')
  }
  expect(calls.every(r=>r.op!=='peerSetup'||!r.expect)).toBe(true)
  expect(errors).toEqual([])
})

test('every attempted confirmation consumes review, including cancellation and uncertain results',async({page})=>{
  const {calls,errors,view,button,peer}=await signs(page)
  const setup=view.getByRole('region',{name:'Agents on another computer'})
  await setup.getByLabel('Other computer').selectOption('Cedar')
  for(const [status,label] of [['cancelled','Cancelled'],['changed','Something changed meanwhile'],
    ['unconfirmed','Not certain'],['unsafe','Not safe to write'],['unavailable','No answer'],
    ['wrong-file','may have changed'],['wrong-backup','may have changed'],['lost','may have changed']]){
    peer.reply=r=>{
      if(!r.expect)return peerReport(r,'update')
      if(status==='lost')throw Error('private transport diagnostics')
      if(status==='wrong-file')return {...peerReport(r,'upgraded'),installed_sha256:oldHash}
      if(status==='wrong-backup')return {...peerReport(r,'upgraded'),backup_sha256:bundleHash}
      return peerReport(r,status)
    }
    const before=calls.length
    await setup.getByRole('button',{name:/^Check/}).click()
    await button('Continue to update').click()
    await expect(setup).toContainText(label)
    await expect(setup).not.toContainText('private transport')
    await expect(setup).not.toContainText('Updated on')
    await expect(button('Continue to update')).toHaveCount(0)
    expect(calls.slice(before).filter(r=>r.op==='peerSetup')).toHaveLength(2)
  }
  expect(errors).toEqual([])
})

test('switching peers, lost metadata and a changed pool discard outstanding reviews',async({page})=>{
  const {calls,errors,view,button,peer,report,snapshot,creation}=await signs(page)
  const setup=view.getByRole('region',{name:'Agents on another computer'})
  const picker=setup.getByLabel('Other computer')
  let finish!:()=>void
  const delayed=new Promise<void>(done=>{finish=done})
  peer.reply=async r=>{await delayed;return peerReport(r,'missing')}
  await picker.selectOption('Cedar')
  await button('Check file').click()
  await expect(setup).toContainText('Asking Cedar')
  await picker.selectOption('Studio')
  await picker.selectOption('Cedar')
  await expect(button('Check file')).toBeDisabled()
  finish()
  await expect(button('Check file')).toBeEnabled()
  await expect(button('Continue to install')).toHaveCount(0)
  await button('Check file').click()
  await expect(button('Continue to install')).toBeVisible()
  await picker.selectOption('Studio')
  await expect(button('Continue to install')).toHaveCount(0)
  await button('Check file').click()
  await expect(button('Continue to install')).toBeVisible()
  creation.failed=true
  await button('Check sign-ins').click()
  await expect(setup.getByRole('alert')).toContainText('Check sign-ins first')
  await expect(button('Continue to install')).toHaveCount(0)
  creation.failed=false
  await button('Check sign-ins').click()
  await expect(button('Check file')).toBeEnabled()
  await button('Check file').click()
  await expect(button('Continue to install')).toBeVisible()
  report.pool_sha256=snapshot.pool_sha256='f'.repeat(64)
  await page.getByRole('button',{name:'Refresh usage and probes',exact:true}).click()
  await expect(picker).toHaveValue('')
  await expect(button('Continue to install')).toHaveCount(0)
  expect(calls.every(r=>r.op!=='peerSetup'||!r.expect)).toBe(true)
  expect(errors).toEqual([])
})

test('an active queue or unsettled call permits inspection and holds the install action',async({page})=>{
  const {calls,errors,view,button,peer,snapshot}=await signs(page)
  const setup=view.getByRole('region',{name:'Agents on another computer'})
  peer.reply=r=>peerReport(r,'missing')
  const refresh=()=>page.getByRole('button',{name:'Refresh usage and probes',exact:true}).click()
  await setup.getByLabel('Other computer').selectOption('Cedar')
  snapshot.queue.consumer_active=true
  await refresh()
  await button('Check file').click()
  await expect(setup.getByRole('alert')).toContainText('Wait until no job runs')
  await expect(button('Continue to install')).toBeDisabled()
  snapshot.queue.consumer_active=false
  snapshot.pending_reservations=1
  await refresh()
  await expect(button('Continue to install')).toBeDisabled()
  snapshot.pending_reservations=0
  await refresh()
  await expect(button('Continue to install')).toBeEnabled()
  expect(calls.filter(r=>r.op==='peerSetup')).toHaveLength(1)
  expect(errors).toEqual([])
})

test('stale and failed sign-in evidence is historical, never a route or a new reading',async({page})=>{
  const {report,button,details,view,calls}=await signs(page,false)
  report.machines.local.observed_at=report.as_of-901
  report.machines.local.fresh=false
  await button('Check sign-ins').click()
  await button('Codex, This computer, Too old').click()
  await expect(details).toContainText('Last recorded tool status: signed in')
  await expect(details).toContainText('Not current.')
  await expect(details.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
  report.machines.local.scan_failed=true
  await button('Check sign-ins').click()
  await button('Codex, This computer, Check failed').click()
  await expect(details).toContainText('Last recorded tool status: signed in')
  report.machines.local.scan_failed=false
  report.machines.local.observed_at=report.as_of+500
  await button('Check sign-ins').click()
  await button('Codex, This computer, Too old').click()
  await expect(details).toContainText('No reliable recorded sign-in result.')
  report.machines.local.observed_at=undefined
  report.machines.local.fresh=false
  await button('Check sign-ins').click()
  await expect(view).toContainText('No computer was checked yet')
  expect(calls.filter(x=>x.op==='accessReport'&&x.refresh)).toHaveLength(4)
})

test('mixed current and unknown results do not promise every sign-in is known',async({page})=>{
  const {report,button,view}=await signs(page,false)
  for(const key of ['claude','devin'] as const)report.machines.local.providers[key]={state:'unknown',evidence:'unavailable',workers:[]}
  await button('Check sign-ins').click()
  await expect(view).toContainText('No known sign-in needs you')
  await expect(view).toContainText('Other results may be unknown, too old or unsupported.')
  await expect(button('Codex, This computer, Signed in')).toBeVisible()
  report.pool_sha256='c'.repeat(64)
  await button('Check sign-ins').click()
  // useReport rejects the mismatched response and retains only the prior row as failed/historical.
  await expect(view.getByRole('alert')).toContainText('Sign-ins could not be checked.')
  await expect(button('Codex, This computer, Check failed')).toBeVisible()
  await expect(button('Codex, This computer, Signed in')).toHaveCount(0)
  await expect(view.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
})
