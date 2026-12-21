import { expect, test, type Page } from '@playwright/test'
import type { AccessReport } from '../src/AccessMatrix'
import type { Operation, Snapshot } from '../src/types'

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

async function signs(page:Page,allIn=true,trusted=true){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:allIn,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    model_sources:[],recovery_windows:[],windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const worker=(peer:string|null)=>{
    const funding={free_slots:1,funded:7,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}
    return {billing:'subscription',remote:!!peer,group:'test',windows:[],state:'ready' as const,peer,
      blocked:null,probe:true,model:null,channel:null,capabilities:[],units:3,context_bytes:16_384,
      slot_limit:1,observation:null,funding}
  }
  snapshot.workers={codex:worker(null),'devin-cedar':worker('Cedar'),'devin-studio':worker('Studio'),'peer-mismatch':worker(null)}
  snapshot.actions.review={readers:[],writer:'devin-cedar'}
  const report=machines(now,hash)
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
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted,allIn,autoRefresh:false,rolling:[]}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    calls.push(r)
    if(r.op==='integrations')return {version:1,pool_sha256:hash,as_of:now,machines:{},routes:{}}
    if(r.op==='accessReport')return report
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
  await page.getByRole('navigation').getByRole('button',{name:'Connections',exact:true}).click()
  const view=page.getByRole('region',{name:'Machine sign-ins'})
  const details=view.getByRole('region',{name:'Sign-in details'})
  const button=(name:string)=>view.getByRole('button',{name,exact:true})
  if(trusted){
    await page.getByRole('button',{name:'Sign-ins',exact:true}).click()
    await expect(view.getByRole('table')).toBeVisible()
    expect(calls).toEqual([{op:'integrations',refresh:false},{op:'accessReport',refresh:false}])
  }
  return {report,calls,errors,view,button,details,clipboard}
}

test('compare CLI status and inspect only workers bound to a matching signed-in host',async({page})=>{
  const {calls,errors,view,button,details}=await signs(page)
  await expect(page.getByRole('button',{name:'Refresh inventory'})).toHaveCount(0)
  await expect(view.getByRole('rowheader')).toHaveCount(6)
  await expect(button('Refresh sign-ins')).toHaveAttribute('title',/Antigravity may contact Google/)
  await expect(details).toContainText('codex login status')
  await button('Claude Code · This computer · Signed out').click()
  await expect(details).toContainText('claude auth status')
  await button('Grok Build · This computer · Unknown').click()
  await expect(details).toContainText('no supported sign-in check')
  await expect(details.locator('code')).toHaveCount(0)
  await button('Devin · This computer · Signed out').click()
  await expect(details).toContainText('devin auth status')
  await expect(details).toContainText('Already signed in on Cedar')
  await expect(button('Sign-in steps')).toHaveAttribute('aria-expanded','false')
  await expect(details).not.toContainText('unlisted')
  await expect(details).not.toContainText('peer-mismatch')
  await expect(button('Inspect devin-studio on Studio')).toBeVisible()
  await button('Inspect devin-cedar on Cedar').click()
  const dialog=page.getByRole('dialog')
  await expect(dialog).toContainText('Devin · Cedar')
  await expect(dialog).toContainText('review')
  await dialog.press('Escape')
  expect(calls).toHaveLength(2)
  expect(errors).toEqual([])
})

test('failed, stale and ambiguous data do not qualify a route even if a cached worker says signed in',async({page})=>{
  const {report,calls,errors,button,details,view}=await signs(page)
  await button('Devin · This computer · Signed out').click()
  report.machines.Cedar.scan_failed=true
  report.machines.Studio.observed_at=report.as_of-900
  report.machines.local.providers.devin={state:'signed_in',evidence:'unavailable',workers:['codex']}
  Object.assign(report.machines.local.providers.devin,{account:'private-identity-fixture'})
  await button('Refresh sign-ins').click()
  await expect(button('Devin · This computer · Unknown')).toBeVisible()
  await expect(button('Devin · Cedar · Check failed')).toBeVisible()
  await expect(button('Devin · Studio · Stale')).toBeVisible()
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
  await button('Devin · This computer · Signed out').click()
  await expect(details.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
  await expect(details).toContainText('devin auth login')
  await expect(view).not.toContainText('Studio')
  await expect(view).not.toContainText('Cedar')
  await expect(view).toContainText('Peer checks require all-in access')
  expect(errors).toEqual([])
})

test('narrow screens can page to the selected service on a different host',async({page})=>{
  await page.setViewportSize({width:730,height:600})
  const {view,button,report,details,errors}=await signs(page)
  for(let i=0;i<32;i++)report.machines['worker-'+i]=report.machines.Studio
  await button('Refresh sign-ins').click()
  await button('Claude Code · This computer · Signed out').click()
  await button('Next machines').click()
  await expect(button('Previous machines')).toBeEnabled()
  await view.getByLabel('Sign-in machine').selectOption('Studio')
  await expect(details).toContainText('Claude Code on Studio')
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('an untrusted pool never requests an inventory or a status check',async({page})=>{
  const {view,calls,errors}=await signs(page,true,false)
  await expect(page.getByText('Review this factory to inspect connected resources.')).toBeVisible()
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
  await button('Refresh sign-ins').click()
  await expect(button('Codex · This computer · Signed out')).toBeVisible()
  const expected:string[]=[]
  for(const [id,label,onComputer,onPeer] of providers){
    for(const [host,command] of [['This computer',onComputer],['Cedar',onPeer]]){
      const unverified=['gemini','grok'].includes(id)
      await button(label+' · '+host+' · '+(unverified?'Unknown':'Signed out')).click()
      await expect(details).toContainText(label+' on '+(host==='Cedar'?host:'this computer'))
      if(unverified)await expect(details).toContainText('Verify with the provider.')
      if(id==='agy')await expect(details).toContainText('Source · agy login --status')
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
  await button('Codex · Cedar · Signed out').click()
  await expect(details).toContainText('Codex on Cedar')
  await expect(details).toContainText('Already signed in on this computer')
  await expect(button('Inspect codex on This computer')).toBeVisible()
  await expect(button('Copy command')).toHaveCount(0)
  await button('Sign-in steps').click()
  await expect(details).toContainText('Run in a terminal on Cedar.')
  clipboard.blocked=true
  await button('Copy command').click()
  await expect(details.getByRole('alert')).toContainText('copy it manually')
  expect(await page.evaluate(()=>window.getSelection()?.toString())).toBe('codex login --device-auth')
  expect(clipboard.copies).toEqual([])
  expect(await details.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  clipboard.blocked=false
  await button('Copy command').click()
  await expect(details.getByRole('alert')).toHaveCount(0)
  expect(clipboard.copies).toEqual(['codex login --device-auth'])
  await button('Codex · This computer · Signed in').click()
  await expect(details).not.toContainText('device-auth')
  await expect(details.getByRole('button',{name:'Copied'})).toHaveCount(0)
  expect(calls).toHaveLength(2)
  expect(errors).toEqual([])
})

test('presence-only tools cannot qualify a route and arbitrary report text never becomes a command',async({page})=>{
  const {report,button,details,view,errors,clipboard}=await signs(page)
  const peer=report.machines.Studio
  peer.providers.grok={state:'signed_in',evidence:'status',workers:['devin-studio']}
  Object.assign(peer.providers.grok,{login:'private-instruction',account:'private-identity'})
  await button('Refresh sign-ins').click()
  await expect(button('Refresh sign-ins')).toBeEnabled()
  await button('Grok Build · Studio · Unknown').click()
  await expect(details.getByRole('button',{name:/^Inspect /})).toHaveCount(0)
  await expect(details).toContainText('Verify with the provider.')
  await button('Sign-in steps').click()
  await button('Copy command').click()
  await expect(button('Copied')).toBeVisible()
  expect(clipboard.copies).toEqual(['grok login --device-auth'])
  await expect(view).not.toContainText('private-')
  await button('Gemini CLI · Studio · Not found').click()
  await expect(details).toContainText('Check its installation')
  await expect(button('Copy command')).toHaveCount(0)
  expect(errors).toEqual([])
})
