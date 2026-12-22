import { type Page } from '@playwright/test'
import { expect, test } from './app'
import type { ProviderReport } from '../src/Providers'
import type { Operation, Snapshot } from '../src/types'

async function resources(page:Page,allIn=true){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const settings={glm:{configured:true},openai:{configured:true,scoped:false},
    anthropic:{configured:false,scoped:true},grok_build:{configured:true}}
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:allIn,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    model_sources:[],recovery_windows:[],windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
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
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted:true,allIn,autoRefresh:false,rolling:[]}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op!=='providers'){errors.push(r.op);return null}
    calls.push(r)
    const stamp=r.refresh?now-8:now-80
    const offer=(at:number)=>({version:1,observed_at:at,plan:'max',other:0,families:[
      {id:'swe-2',tiers:{free:['swe-2-max']}},
      {id:'glm',tiers:r.refresh?{free:['glm-5.3','glm-5.4'],low:['glm-5.2']}:{low:['glm-5.3','glm-5.2']}},
    ]})
    const host=(at:number)=>({version:1,observed_at:at,devin:offer(at),grok:null,cloud:null})
    const report:ProviderReport={version:1,as_of:now,pool_sha256:hash,settings,accounts:{},
      machines:{local:host(stamp),peer:host(stamp),older:host(now-900),other:{scan_failed:true}}}
    if(r.cloud)report.machines.local={...host(stamp),cloud:{version:1,observed_at:now,
      state:'ok',models:['grok-4.6'],cloud_key:true,billing:'unknown'}}
    return report
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {catalogFixture:(frame:unknown)=>Promise<unknown>;copyFixture:(text:string)=>Promise<void>}
    Object.defineProperty(navigator,'clipboard',{value:{writeText:(text:string)=>shell.copyFixture(text)}})
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.catalogFixture(frame)
    }}})
  })
  await page.goto('/')
  await page.getByRole('navigation').getByRole('button',{name:'Usage',exact:true}).click()
  await page.getByRole('button',{name:'Resources',exact:true}).click()
  const machine=page.getByLabel('Provider machine')
  await expect(machine).toBeVisible()
  expect(calls).toEqual([{op:'providers',refresh:false}])
  return {calls,errors,copies,machine,button:(name:string)=>page.getByRole('button',{name,exact:true})}
}

test('provider catalogs expose only fresh, exact preview setup and keep cloud discovery explicit',async({page})=>{
  const {calls,errors,copies,machine,button}=await resources(page)
  await expect(page.getByText('Organization unset')).toBeVisible()
  await expect(page.getByText('Workspace set')).toBeVisible()
  await page.getByLabel('Search Devin models').fill('glm-5.3')
  await expect(button('Copy preview command')).toHaveCount(0)
  await button('Refresh catalogs').click()
  await button('Clear model search').click()
  await button('Changes 2').click()
  await expect(page.getByText(/Previously low/)).toBeVisible()
  await button('Copy preview command').click()
  await expect.poll(()=>copies.length).toBe(1)
  expect(copies[0]).toBe('spool init devin-preview --track devin-max --all-in --connect devin --devin-workspace "TRUSTED_EMPTY_FOLDER" --follow-models --devin-preview glm-5.3')
  await button('glm-5.4 Free').click()
  await expect(page.getByText(/Added to this catalog/)).toBeVisible()
  await machine.selectOption('peer')
  await expect(button('Changes 2')).toHaveCount(0)
  await button('glm-5.3 Free').click()
  await expect(page.getByText(/local CLI must also list/)).toBeVisible()
  await expect(button('Check cloud')).toHaveCount(0)
  await machine.selectOption('older')
  await button('glm-5.3 Free').click()
  await expect(page.getByText('Refresh catalogs for a current preview command.')).toBeVisible()
  await expect(button('Copy preview command')).toHaveCount(0)
  await machine.selectOption('other')
  await expect(page.getByText('Machine check failed')).toBeVisible()
  await machine.selectOption('local')
  expect(calls.at(-1)).toEqual({op:'providers',refresh:true,cloud:false})
  await button('Check cloud').click()
  await expect(page.getByText('grok-4.6')).toBeVisible()
  expect(calls.at(-1)).toEqual({op:'providers',refresh:true,cloud:true})
  expect(errors).toEqual([])
})

test('local-only view still offers CLI refresh without enabling Build Cloud checks',async({page})=>{
  await page.setViewportSize({width:790,height:580})
  const {button,calls,errors}=await resources(page,false)
  await expect(button('Check cloud')).toHaveCount(0)
  await expect(button('Access settings')).toBeVisible()
  await button('Refresh catalogs').click()
  await expect(button('Changes 2')).toBeVisible()
  expect(await page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(3)
  expect(calls).toEqual([{op:'providers',refresh:false},{op:'providers',refresh:true,cloud:false}])
  expect(errors).toEqual([])
})
