import { join } from 'node:path'
import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import type { ProviderReport } from '../src/Providers'
import type { Operation, Snapshot } from '../src/types'

async function resources(page:Page,allIn=true,tools=['devin','grok']){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const settings={grok_build:{configured:true}}
  const cloud:{state:'ok'|'offline'}={state:'ok'}
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:allIn,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{},collectors:{},mix:{calls:{}},
    disabled_workers:Object.fromEntries(tools.map(id=>[id,{billing:'subscription',group:id,remote:false,windows:[],provider:id}])),
    workers:{helper:{billing:'subscription',group:'devin',remote:false,windows:[],provider:'devin',peer:null,state:'ready',blocked:null,probe:true,model:'glm-5.2',
      capabilities:[],units:1,context_bytes:16_384,slot_limit:1,observation:null,
      funding:{free_slots:1,funded:7,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}}},
    actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const calls:Operation[]=[]
  const errors:string[]=[]
  const copies:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('copyFixture',(text:string)=>copies.push(text))
  await page.exposeFunction('catalogFixture',(frame:{token:string;request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted:true,allIn,autoRefresh:false},grokBinding:hash}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op==='grokUsage'||r.op==='integrations')return null
    if(r.op==='compute')return {version:1,as_of:now,pool_sha256:hash,machines:{}}
    if(r.op!=='providers'){errors.push(r.op);return null}
    calls.push(r)
    const stamp=r.refresh?now-8:now-80
    const offer=(at:number)=>({version:1,observed_at:at,plan:'max',other:0,families:[
      {id:'swe-2',tiers:{free:['swe-2-max']}},
      {id:'glm',tiers:r.refresh?{free:['glm-5.3','glm-5.4'],low:['glm-5.2']}:{low:['glm-5.3','glm-5.2']}},
    ]})
    const host=(at:number)=>({version:1,observed_at:at,devin:offer(at),grok:null,cloud:null})
    const report:ProviderReport={version:1,as_of:now,pool_sha256:hash,settings,accounts:{devin:{billing:'subscription',slots:1,active:0,spent:0,limit:9,windows:{},
      workers:{helper:{enabled:true,host:'local',model:'glm-5.2',windows:[],included_only:false}}}},
      sessions:{antigravity:'none',claude:'hosted_session',codex:'hosted_session',devin:'local',gemini:'none',grok:'local'},
      machines:{local:host(stamp),peer:host(stamp),older:host(now-900),other:{scan_failed:true}}}
    if(r.cloud)report.machines.local={...host(stamp),cloud:{version:1,observed_at:now,
      state:cloud.state,models:cloud.state==='ok'?['grok-4.6']:[],cloud_key:true,billing:'unknown'}}
    return report
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {catalogFixture:(frame:unknown)=>Promise<unknown>;copyFixture:(text:string)=>Promise<void>}
    Object.defineProperty(navigator,'platform',{value:'MacIntel'})
    Object.defineProperty(navigator,'clipboard',{value:{writeText:(text:string)=>shell.copyFixture(text)}})
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.catalogFixture(frame)
    }}})
  })
  await page.goto('/')
  await visit(page,'Connections')
  await page.getByRole('button',{name:tools.length>1?'Devin and Grok':'Devin',exact:true}).click()
  const machine=page.getByLabel('Computer',{exact:true})
  await expect(machine).toBeVisible()
  expect(calls).toEqual([{op:'providers',refresh:false}])
  return {calls,errors,copies,cloud,machine,button:(name:string)=>page.getByRole('button',{name,exact:true})}
}

test('provider catalogs expose only fresh, exact preview setup and keep cloud discovery explicit',async({page})=>{
  const {calls,errors,copies,cloud,machine,button}=await resources(page)
  await page.getByLabel('Search Devin models').fill('glm-5.3')
  await expect(button('Copy preview command')).toHaveCount(0)
  await button('Check models').click()
  await button('Clear model search').click()
  await button('Changes 2').click()
  await expect(page.getByText(/Its price was low/)).toBeVisible()
  await button('Copy preview command').click()
  await expect.poll(()=>copies.length).toBe(1)
  expect(copies[0]).toBe('spool init devin-preview --track devin-max --all-in --connect devin --devin-workspace "TRUSTED_EMPTY_FOLDER" --devin-preview glm-5.3')
  await button('glm-5.4 Free').click()
  await expect(page.getByText(/New since/)).toBeVisible()
  await machine.selectOption('peer')
  await expect(button('Changes 2')).toHaveCount(0)
  await button('glm-5.3 Free').click()
  await expect(page.getByText(/Devin on this computer must list it as free as well/)).toBeVisible()
  await expect(button('Check cloud')).toHaveCount(0)
  await machine.selectOption('older')
  await button('glm-5.3 Free').click()
  await expect(page.getByText('Check models to get a current command for it.')).toBeVisible()
  await expect(button('Copy preview command')).toHaveCount(0)
  await machine.selectOption('other')
  await expect(page.getByText('The check failed')).toBeVisible()
  await machine.selectOption('local')
  expect(calls.at(-1)).toEqual({op:'providers',refresh:true,cloud:false})
  cloud.state='offline'
  await button('Check cloud').click()
  await expect(page.getByText('No connection',{exact:true})).toBeVisible()
  cloud.state='ok'
  await button('Check cloud').click()
  await expect(page.getByText('grok-4.6')).toBeVisible()
  expect(calls.at(-1)).toEqual({op:'providers',refresh:true,cloud:true})
  await button('Show weekly usage').click()
  await expect(page.getByRole('region',{name:'Grok weekly usage'})).toBeVisible()
  expect(errors).toEqual([])
})

test('local-only view still offers CLI refresh without enabling Build Cloud checks',async({page})=>{
  await page.setViewportSize({width:790,height:580})
  const {button,calls,errors}=await resources(page,false)
  await expect(button('Check cloud')).toHaveCount(0)
  await expect(button('Review access')).toBeVisible()
  await button('Check models').click()
  await expect(button('Changes 2')).toBeVisible()
  expect(await page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(3)
  expect(calls).toEqual([{op:'providers',refresh:false},{op:'providers',refresh:true,cloud:false}])
  expect(errors).toEqual([])
})

test('a model names the agents that use it, and what nobody uses has no section',async({page})=>{
  const {errors,button}=await resources(page,true,['devin'])
  const model=page.getByRole('complementary',{name:'Selected Devin model'})
  await expect(model).toContainText('No agent uses it')
  await button('glm-5.2 Low').click()
  await expect(model).toContainText('Used byhelper')
  await expect(page.getByRole('heading',{name:/^Devin/,level:2})).toBeVisible()
  await expect(page.getByRole('heading',{name:/Grok/})).toHaveCount(0)
  expect(errors).toEqual([])
})

test('an included SWE model is said to cover Devin CLI and Desktop, not Devin Cloud',async({page})=>{
  const {button,calls,errors}=await resources(page,true,['devin'])
  const model=page.getByRole('complementary',{name:'Selected Devin model'})
  await button('swe-2-max Free').click()
  await expect(model).toContainText('Included in your plan in Devin CLI and Devin Desktop. This does not cover Devin Cloud sessions.')
  await button('glm-5.2 Low').click()
  await expect(model).not.toContainText('Included in your plan')
  expect(calls).toEqual([{op:'providers',refresh:false}])
  expect(errors).toEqual([])
})

test('each maker says whether its cloud sessions are set up, and looking starts none',async({page})=>{
  const {calls,errors,copies,button}=await resources(page)
  const makers=page.getByRole('region',{name:'Cloud sessions'}).getByRole('listitem')
  await expect(makers).toHaveText(['ClaudeSet up','CodexSet up','DevinOnly local','GrokOnly local','AntigravityNot set up','Gemini CLINot set up'])
  await expect(makers.locator('img[data-brand]')).toHaveCount(6)
  await button('Copy link to the setup').click()
  await expect.poll(()=>copies).toEqual(['https://github.com/ashlrai/spool/blob/main/docs/hosted.md#sessions-in-the-cloud'])
  expect(calls).toEqual([{op:'providers',refresh:false}])
  for(const width of [1440,585]){
    await page.setViewportSize({width,height:900})
    await makers.last().scrollIntoViewIfNeeded()
    expect(await page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(3)
    if(process.env.SPOOL_TEST_SHOTS)for(const theme of ['light','dark']){
      await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
      await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,`cloud-routes-${theme}-${width}.png`),animations:'disabled'})
    }
  }
  expect(errors).toEqual([])
})
