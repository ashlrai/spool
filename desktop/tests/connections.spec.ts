import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import type { ConnectionReport } from '../src/Connections'
import type { Account, Operation, Snapshot } from '../src/types'

type Machine=ConnectionReport['machines'][string]
const now=Math.floor(Date.now()/1000),hash='b'.repeat(64)
const list=(...items:object[])=>({state:'ok',items:items.map(i=>({enabled:true,callable:null,reachable:null,auth:'unknown',tools:null,...i})),other:0})
const none={state:'missing',items:[],other:0}
const unread:Machine={connectors:null,scan_failed:false,software:null}
function machine():Machine{
  const tool=(current:string|null,state:string)=>({state,current,available:current,observed_at:now-600,manager:'npm',detail:'latest_release'})
  return {scan_failed:false,software:{version:1,platform:'macos',observed_at:now-600,tools:{codex:tool('0.179.0','current'),gemini:tool(null,'missing')}},
    connectors:{version:1,observed_at:now-600,refresh:true,sources:{codex_apps:list({id:'github',callable:true,tools:42}),codex_plugins:list({id:'browser'}),
      codex_mcp:list({id:'playwright',reachable:true,tools:21},{id:'supabase',auth:'signed_out'}),claude_plugins:none,node_sdks:list(),python_sdks:list()}}} as unknown as Machine
}

async function connections(page:Page,machines:Record<string,Machine>,as_of=now,accounts?:Account[]){
  const snapshot={pool_sha256:hash,as_of,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    accounts,windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]}} as Snapshot
  const errors:string[]=[],calls:Operation[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('connectionsFixture',({request:r}:{request:Operation})=>{
    calls.push(r)
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:true,autoRefresh:false}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op==='compute')return {version:1,as_of:now,pool_sha256:hash,machines:{}}
    if(r.op==='integrations')return {version:1,pool_sha256:hash,as_of,machines}
    if(r.op==='accessReport')return {version:1,pool_sha256:hash,as_of:now,machines:Object.fromEntries(Object.keys(machines).map(id=>[id,{scan_failed:false,fresh:false,providers:{}}]))}
    errors.push(r.op);return null
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {connectionsFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.connectionsFixture(frame)}})
  })
  await page.goto('/')
  await visit(page,'Connections')
  return {view:page.locator('.connections'),errors,calls}
}
const names=(page:Page)=>page.locator('.cnEntry .cnTitle strong')

test('what needs somebody stands first, and a tool that says the same everywhere is one line',async({page})=>{
  const studio=machine()
  studio.connectors!.sources.codex_plugins.items[0].enabled=false
  const {view,errors}=await connections(page,{local:machine(),studio})
  await expect(view.locator('.lead')).toHaveText('1 tool needs you')
  await expect(view.locator('.intro')).toContainText('5 tools on 2 computers, read 10m ago.')
  await expect(names(page)).toHaveText(['Supabase','GitHub','Browser','Playwright','Browser'])
  await expect(view.getByRole('region',{name:'Needs you'}).locator('.cnEntry')).toHaveText(/^Supabase.*All computers.*Signed out/)
  await expect(page.locator('.cnEntry').filter({hasText:'Browser'})).toHaveText([/This computer.*Enabled/,/studio.*Disabled/])
  // A tool that is not there has no plugins to list. Nothing is wrong with that.
  await expect(view).not.toContainText('Not everything was read')
  await expect(view.getByRole('status')).toBeEmpty()
  await view.getByLabel('Computer').selectOption('studio')
  await view.getByLabel('Filter tools').fill('mcp')
  await expect(names(page)).toHaveText(['Supabase','Playwright'])
  await expect(view.getByRole('status')).toContainText('2 results')
  await view.getByRole('button',{name:'Clear filters'}).click()
  await view.getByLabel('State').selectOption('Needs attention')
  await expect(names(page)).toHaveText(['Supabase'])
  // With the keyboard: open the row, close it, and stand on it again.
  const row=page.locator('.cnEntry')
  await row.focus()
  await page.keyboard.press('Enter')
  const sheet=page.getByRole('dialog',{name:'Supabase details'})
  await expect(sheet).toContainText('Signed out')
  await expect(sheet).toContainText('Supabase elsewhere')
  await page.keyboard.press('Escape')
  await expect(sheet).toHaveCount(0)
  await expect(row).toBeFocused()
  expect(errors).toEqual([])
})

test('MCP servers share a line only when their tool counts agree',async({page})=>{
  function server(tools:number|null){
    const host=machine(), sources=host.connectors!.sources
    sources.codex_apps.items=[]
    sources.codex_plugins.items=[]
    sources.codex_mcp.items=[{id:'playwright',enabled:null,callable:null,reachable:true,auth:'unknown',tools}]
    return host
  }
  const old=server(21)
  old.scan_failed=true
  old.connectors!.observed_at=now-86400
  const {view,errors,calls}=await connections(page,{local:server(21),desk:server(21),lab:server(0),studio:server(null),old})
  const rows=view.locator('.cnEntry')
  await expect(rows.locator('.cnLocation')).toHaveText(['This computer, desk','lab','old','studio'])
  await expect(rows.locator('.cnTitle small')).toHaveText(['21 tools','0 tools','21 tools'])
  await expect(rows.filter({hasText:'studio'}).locator('.cnTitle small')).toHaveCount(0)
  await expect(rows.filter({hasText:'Older reading'}).locator('.cnLocation')).toHaveText('old')
  await rows.filter({hasText:'studio'}).click()
  await expect(page.getByRole('dialog').locator('.detail').filter({hasText:'Tools'}).locator('div')).toHaveText('Unknown')
  expect(calls.filter(r=>'refresh' in r&&r.refresh)).toEqual([])
  expect(errors).toEqual([])
})

test('one computer needs no column for it, and what was not read is said',async({page})=>{
  const local=machine()
  local.connectors!.sources.codex_mcp={state:'failed',items:[],other:0}
  const {view,errors}=await connections(page,{local})
  await expect(view.locator('.lead')).toHaveText('No known tool needs you; readings incomplete')
  await expect(names(page)).toHaveText(['GitHub','Browser'])
  await expect(view.getByLabel('Computer')).toHaveCount(0)
  await expect(page.locator('.cnEntry').first()).not.toContainText('This computer')
  await view.getByText('Not everything was read').click()
  await expect(view.locator('.cnUnread')).toContainText('Codex MCP: could not be read.')
  expect(errors).toEqual([])
})

test('a reading of a day or more does not show that a tool works now',async({page})=>{
  const aged=(age:number)=>{const host=machine();host.connectors!.observed_at=now-age;return host}
  const {view,errors,calls}=await connections(page,{local:aged(600),studio:aged(3*86400)})
  // The oldest reading counts, so that studio does not look as new as this computer.
  await expect(view.locator('.intro')).toContainText('read 3d 0h ago')
  const github=page.locator('.cnEntry').filter({hasText:'GitHub'})
  await expect(github).toHaveText([/This computer.*Ready$/,/studio.*ReadyOlder reading$/])
  await expect(github.locator('.status')).toHaveClass(['status good','status dim'])
  // A fault is not forgotten because it is old.
  await expect(view.getByRole('region',{name:'Needs you'}).locator('.status')).toHaveClass(['status warn','status warn'])
  await github.filter({hasText:'studio'}).click()
  await expect(page.getByRole('dialog')).toContainText('This was read more than a day ago. This is an older reading.')
  await page.getByRole('dialog').getByRole('button',{name:/This computer/}).click()
  await expect(page.getByRole('dialog').locator('.hint')).toHaveCount(0)
  await expect(page.getByRole('dialog').getByRole('button',{name:/studio/})).toContainText('studio, older reading')
  expect(calls.filter(r=>'refresh' in r&&r.refresh)).toEqual([])
  expect(errors).toEqual([])
})

test('when every reading is old, nothing is said to be fine now',async({page})=>{
  const local=machine()
  local.connectors!.observed_at=now-86400
  local.connectors!.sources.codex_mcp.items=[]
  const {view,errors}=await connections(page,{local})
  await expect(view.locator('.lead')).toHaveText('No current tool reading')
  await expect(view.locator('.intro')).toContainText('read 1d 0h ago')
  await expect(view.locator('.cnEntry .status')).toHaveClass(['status dim','status dim'])
  expect(errors).toEqual([])
})

test('a computer that lists no tool still counts by the age of its reading',async({page})=>{
  const bare=(age:number)=>{
    const host=machine()
    host.connectors!.observed_at=now-age
    for(const source of Object.values(host.connectors!.sources))source.items=[]
    return host
  }
  const local=machine()
  local.connectors!.observed_at=now-86400
  local.connectors!.sources.codex_mcp.items=[]
  const machines:Record<string,Machine>={local:bare(86400)}
  const {view,errors}=await connections(page,machines)
  await expect(view.locator('.lead')).toHaveText('No current tool reading')
  // A fresh empty list is a current reading beside old tools elsewhere.
  Object.assign(machines,{local,studio:bare(600)})
  await page.reload()
  await visit(page,'Connections')
  await expect(view.locator('.intro')).toContainText('2 tools on 2 computers')
  await expect(view.locator('.lead')).toHaveText('No known tool needs you; readings incomplete')
  expect(errors).toEqual([])
})

test('a reading from the future or without a time is not current',async({page})=>{
  const at=(observed_at:number|null)=>{
    const host=machine()
    host.connectors!.observed_at=observed_at as number
    host.connectors!.sources.codex_mcp.items.pop()
    return host
  }
  const {view,errors}=await connections(page,{local:at(now+3600),studio:at(null)},now+3600)
  await expect(view.locator('.lead')).toHaveText('No current tool reading')
  await expect(view.locator('.intro')).toContainText('3 tools on 2 computers.')
  const github=page.locator('.cnEntry').filter({hasText:'GitHub'})
  await expect(github).toHaveText(/ReadyTime not trusted$/)
  await expect(github.locator('.status')).toHaveClass('status dim')
  await github.click()
  const sheet=page.getByRole('dialog')
  await expect(sheet.locator('.hint')).toHaveText('The time of this reading is missing or in the future, so it does not show what works now.')
  await expect(sheet.getByRole('button',{name:/studio/})).toContainText('studio, time not trusted')
  await sheet.getByRole('button',{name:/studio/}).click()
  await expect(sheet).toContainText('ReadUnknown')
  expect(errors).toEqual([])
})

test('a fault stays when the time is not trusted, and one such time hides the age of all',async({page})=>{
  const studio=machine()
  studio.connectors!.observed_at=now+3600
  studio.scan_failed=true
  const {view,errors}=await connections(page,{local:machine(),studio})
  await expect(view.locator('.intro')).toContainText('8 tools on 2 computers.')
  const fault=view.getByRole('region',{name:'Needs you'}).locator('.cnEntry').filter({hasText:'studio'})
  await expect(fault.locator('.status')).toHaveClass('status warn')
  await fault.click()
  await expect(page.getByRole('dialog').locator('.hint')).toHaveText(/^The last check failed\. The time of this reading is missing or in the future/)
  expect(errors).toEqual([])
})

test('a report dated in the future does not age what was just read',async({page})=>{
  const {view,errors}=await connections(page,{local:machine()},now+3*86400)
  await expect(view.locator('.intro')).toContainText('read 10m ago.')
  await expect(page.locator('.cnEntry').filter({hasText:'GitHub'}).locator('.status')).toHaveClass('status good')
  await expect(view).not.toContainText('Older reading')
  expect(errors).toEqual([])
})

test('a reading taken between two ticks of the page is not from the future',async({page})=>{
  await page.clock.install()
  const machines={local:machine()}
  const {view,errors}=await connections(page,machines)
  const intro=view.locator('.intro')
  await expect(intro).toContainText('read 10m ago.')
  await page.clock.fastForward(5000)
  machines.local.connectors!.observed_at=await page.evaluate(()=>Math.floor(Date.now()/1000))
  await view.getByRole('button',{name:'Check tools'}).click()
  await expect(intro).toContainText('read Just now.')
  await expect(page.locator('.cnEntry').filter({hasText:'GitHub'}).locator('.status')).toHaveClass('status good')
  expect(errors).toEqual([])
})

test('before the first check each view asks for it once, and the tabs keep the focus',async({page})=>{
  const {view,errors,calls}=await connections(page,{local:unread,studio:unread})
  await expect(view.locator('.empty')).toHaveText(/^No tools were read yet.*A check can start the MCP servers/)
  await expect(view.getByRole('table')).toHaveCount(0)
  await expect(view.getByRole('searchbox')).toHaveCount(0)
  const tab=view.getByRole('button',{name:'Sign-ins',exact:true})
  await tab.focus()
  await page.keyboard.press('Enter')
  await expect(view.locator('.empty')).toHaveText(/^No computer was checked yet/)
  await expect(view.getByRole('table')).toHaveCount(0)
  await expect(tab).toBeFocused()
  await expect(view.getByRole('button',{name:/^Check /})).toHaveText('Check sign-ins')
  expect(calls.filter(r=>'refresh' in r&&r.refresh)).toEqual([])
  expect(errors).toEqual([])
})

test('every agent of the table can be found and joined from here',async({page})=>{
  const {view,errors}=await connections(page,{local:machine()})
  await view.getByRole('button',{name:'Agents'}).click()
  for(const [name,some] of [['Coding agents','Cursor'],['Persistent agents','Instinct'],['Apps for many agents','Conductor']] as const)
    await expect(view.getByRole('region',{name}).locator('.cnTitle').filter({hasText:some})).toBeVisible()
  await view.getByLabel('Filter agents').fill('openclaw')
  await expect(names(page)).toHaveText(['OpenClaw'])
  await page.evaluate(()=>Object.defineProperty(navigator,'clipboard',{value:{writeText:async(text:string)=>{document.title=text}}}))
  await view.getByRole('button',{name:'Copy the command for OpenClaw'}).click()
  await expect(page).toHaveTitle('spool pool --connect openclaw --project FOLDER')
  expect(errors).toEqual([])
})

test('persistent agent guides distinguish configuration from connection and keep both copy actions',async({page})=>{
  const entries=[
    ['chatgpt-dot','OpenAI Dot','https://learn.chatgpt.com/docs/dots'],
    ['claude-duet','Claude Duet','https://support.claude.com/en/articles/17631495-get-started-with-claude-duet'],
    ['instinct','Instinct','https://instinct.com/'],
    ['grok-bot','Grok Bot','https://docs.grok.com/grok-bot/overview'],
    ['devin-bot','Devin Bot','https://docs.devin.ai/work-with-devin/bots'],
    ['meta-muse','Meta Muse','https://about.fb.com/news/2026/09/the-biggest-news-from-connect-2026/'],
  ] as const
  const accounts:Account[]=entries.filter(([id])=>!['instinct','meta-muse'].includes(id)).map(([kind,name])=>({id:kind,name,kind:'Persistent agent',state:'no_limit',groups:[],workers:[],limits:[],teammate:{kind,state:'unseen',open:[]}}))
  const {view,errors,calls}=await connections(page,{local:machine()},now,accounts)
  await view.getByRole('button',{name:'Agents'}).click()
  await page.evaluate(()=>Object.defineProperty(navigator,'clipboard',{value:{writeText:async(text:string)=>{document.title=text}}}))
  const group=view.getByRole('region',{name:'Persistent agents'})
  await expect(group.getByText('Connected',{exact:true})).toHaveCount(0)
  await expect(group).toContainText('A configured teammate is not a confirmed provider session.')
  for(const [id,name,url] of entries){
    const row=group.locator('.cnEntry').filter({has:page.getByText(name,{exact:true})})
    await expect(row).toHaveCount(1)
    await expect(row.getByText('Configured',{exact:true})).toHaveCount(['instinct','meta-muse'].includes(id)?0:1)
    const provider=row.getByRole('button',{name:`Copy provider link for ${name}`})
    await provider.focus();await page.keyboard.press('Enter')
    await expect(page).toHaveTitle(url)
    await row.getByRole('button',{name:`Copy the link to the steps for ${name}`}).click()
    await expect(page).toHaveTitle('https://spoolsf.com/docs/persistent-agents#what-each-one-needs')
    await expect(page).toHaveURL('http://127.0.0.1:1421/')
  }
  await page.setViewportSize({width:820,height:860})
  await view.getByLabel('Filter agents').fill('Devin Bot')
  const provider=group.getByRole('button',{name:'Copy provider link for Devin Bot'})
  await provider.scrollIntoViewIfNeeded()
  const box=await provider.boundingBox()
  expect(box&&box.x>=0&&box.x+box.width<=820).toBeTruthy()
  await expect(provider).toBeVisible()
  expect(await group.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true)
  expect(calls.map(r=>r.op).filter(op=>!['bootstrap','catalog','outside','history','snapshot','integrations','accessReport','compute'].includes(op))).toEqual([])
  expect(errors).toEqual([])
})

test('documentation references remain separate from connected agents and copy only official links',async({page})=>{
  const {view,errors,calls}=await connections(page,{local:machine()})
  await view.getByRole('button',{name:'Agents'}).click()
  const desktop=view.getByRole('region',{name:'Other desktop and cloud surfaces (reference only)'})
  const server=view.getByRole('region',{name:'Potential model servers (reference only)'})
  for(const group of [desktop,server]){
    await expect(group.locator('.cnEntry')).toHaveCount(5)
    await expect(group.getByText('Reference only',{exact:true})).toHaveCount(5)
    await expect(group.getByText('Connected',{exact:true})).toHaveCount(0)
  }
  await view.getByLabel('Filter agents').fill('Grok Build')
  const row=desktop.locator('.cnEntry')
  await expect(row).toHaveCount(1)
  await expect(row).toContainText('Grok Build Agents Window')
  await expect(row).toContainText('No native desktop route verified')
  await expect(view.getByRole('region',{name:'Coding agents'})).toContainText('Grok Build')
  await page.evaluate(()=>Object.defineProperty(navigator,'clipboard',{value:{writeText:async(text:string)=>{document.title=text}}}))
  await row.getByRole('button',{name:'Copy the official documentation for Grok Build Agents Window'}).click()
  await expect(page).toHaveTitle('https://docs.grok.com/build/agents-window/help/getting-started/install')
  await view.getByLabel('Filter agents').fill('vLLM')
  await expect(server.locator('.cnEntry')).toHaveCount(1)
  await server.getByRole('button',{name:'Copy the official documentation for vLLM'}).focus()
  await page.keyboard.press('Enter')
  await expect(page).toHaveTitle('https://docs.vllm.ai/en/latest/serving/online_serving/openai_compatible_server/')
  expect(calls.filter(r=>'refresh' in r&&r.refresh)).toEqual([])
  expect(errors).toEqual([])
})

test('a missing computer does not turn partial tool evidence into an all-clear',async({page})=>{
  const clear=()=>{const host=machine();host.connectors!.sources.codex_mcp.items.pop();return host}
  const machines:Record<string,Machine>={local:clear(),studio:unread}
  const {view,errors}=await connections(page,machines)
  await expect(view.locator('.lead')).toHaveText('No known tool needs you; readings incomplete')
  await expect(view.getByText('Not everything was read')).toBeVisible()
  machines.studio=clear()
  await view.getByRole('button',{name:'Check tools'}).click()
  await expect(view.locator('.lead')).toHaveText('No tool needs you')
  machines.studio=machine()
  machines.studio.scan_failed=true
  await view.getByRole('button',{name:'Check tools'}).click()
  // An actual retained fault remains actionable, even in a partial report.
  await expect(view.locator('.lead')).toHaveText('1 tool needs you')
  await expect(view.getByRole('region',{name:'Needs you'})).toContainText('Supabase')
  expect(errors).toEqual([])
})

test('a failed check without a reading cannot report an all-clear',async({page})=>{
  const {view,errors}=await connections(page,{local:{...unread,scan_failed:true}})
  await expect(view.locator('.lead')).toHaveText('No current tool reading')
  await expect(view.getByText('Not everything was read')).toBeVisible()
  expect(errors).toEqual([])
})
