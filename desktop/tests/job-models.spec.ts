import { expect, type Locator, type Page } from '@playwright/test'
import { visit } from './app'
import { createFleet, nativeBridge, test } from './native'
import type { Job, Snapshot, Uses } from '../src/types'

const model=(words:string,id:string,mark:string,effort:string,fast=false):Omit<Uses,'from'>=>({
  words,name:words,model:id,mark,effort,fast,exact:true
})
async function wraps(label:Locator){
  await expect(label).toBeVisible()
  const size=await label.evaluate(e=>({
    client:e.clientWidth,scroll:e.scrollWidth,height:e.clientHeight,line:parseFloat(getComputedStyle(e).lineHeight)
  }))
  expect(size.client).toBeGreaterThan(0)
  expect(size.scroll).toBeLessThanOrEqual(size.client+1)
  expect(size.height).toBeGreaterThan(size.line)
}

async function setup(page:Page,native:ReturnType<typeof nativeBridge>){
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','example')
  await native.trust()
  const first=model('Opus 5.6 extra high, fast','opus-5.6','claude','extra high',true)
  const second=model('Gemini 4 Neon low','gemini-4-neon-low','gemini','low')
  const current=model('Gemini 4 Neon high','gemini-4-neon-high','gemini','high')
  const selected=model('Gemini 4 Neon medium','gemini-4-neon-medium','gemini','medium')
  const long=model('Gemini 4 Neon '+ 'long'.repeat(24)+' medium','test-model-long','gemini','medium')
  await native.load(page,async(op,said)=>{
    if(op.op!=='snapshot')return said
    const s=said as Snapshot,seed=s.queue.jobs[0],at=s.as_of
    const job=(id:string,status:string,extra:Partial<Job>={}):Job=>({
      ...seed,id,run:'q-'+id,writer:'agy',status,pending:false,updated_at:at-60,...extra
    })
    const call={workers:['agy','local'],role:'writer',step:1,at:at-10,uses:{agy:selected}}
    const jobs=[
      job('older-model','verified',{uses:first}),
      job('later-model','verified',{uses:second}),
      job('missing-model','verified',{uses:undefined}),
      job('unconfirmed-model','failed',{pending:true,uses:first}),
      job('unknown-pending-model','verified',{pending:undefined,uses:first}),
      job('long-model','verified',{uses:long}),
      job('running-model','running',{pending:true,uses:first,calling:call}),
      job('paused-model','paused',{uses:second,calling:call}),
    ]
    return {...s,workers:{...s.workers,agy:{...s.workers.agy,uses:{...current,from:{},title:current.words}}},
      queue:{...s.queue,consumer_active:true,jobs,counts:{verified:5,failed:1,running:1,paused:1},
        away:[job('away-model','running',{uses:first,calling:call,away:{id:42,title:'Away work',status:'open'}})]}}
  })
  const recent=page.getByRole('table',{name:'Recent work'})
  const row=(table:Locator,id:string)=>table.getByRole('row').filter({hasText:id})
  async function inspect(table:Locator,id:string){
    const r=row(table,id)
    await expect(r.getByRole('button')).toHaveAttribute('aria-description','Open job details, including model evidence')
    await expect(r).not.toContainText('Gemini 4 Neon high')
    await r.getByRole('button').click()
    const dialog=page.getByRole('dialog')
    await expect(dialog).toBeVisible()
    const evidence=dialog.getByRole('group',{name:'Model evidence'})
    await expect(evidence).toBeVisible()
    await expect(evidence).not.toContainText('Gemini 4 Neon high')
    return evidence
  }
  const close=async()=>{await page.keyboard.press('Escape');await expect(page.getByRole('dialog')).toBeHidden()}
  async function recorded(table:Locator,id:string,uses:Omit<Uses,'from'>,source:'Reported'|'Selected'){
    const evidence=await inspect(table,id)
    await expect(evidence.getByText(source+' model',{exact:true})).toBeVisible()
    await expect(evidence.getByText(uses.words,{exact:true})).toBeVisible()
    await expect(evidence.getByText(uses.model!,{exact:true})).toBeVisible()
    await expect(evidence.locator('.jobModelIdentity img[data-brand="antigravity"]')).toBeVisible()
    await expect(evidence.locator('.jobModelWords img[data-brand="'+uses.mark+'"]')).toBeVisible()
    await expect(evidence).toContainText('Not a provider confirmation.')
    return evidence
  }
  async function unknown(table:Locator,id:string){
    const evidence=await inspect(table,id)
    await expect(evidence.getByText('Model unknown',{exact:true})).toBeVisible()
    await expect(evidence).not.toContainText('Selected model')
    await expect(evidence).not.toContainText('Reported model')
    await close()
  }
  async function active(working:Locator){
    const evidence=await recorded(working,'running-model',selected,'Selected')
    await expect(evidence.getByText('Model unknown',{exact:true})).toBeVisible()
    await expect(evidence).not.toContainText(first.words)
    await close()
  }
  async function paused(){
    const paused=page.getByRole('row').filter({hasText:'paused-model'})
    await paused.getByRole('button').click()
    const evidence=page.getByRole('group',{name:'Model evidence'})
    await expect(evidence.getByText('Model unknown',{exact:true})).toBeVisible()
    await expect(evidence).not.toContainText('Selected model')
    await expect(evidence).not.toContainText('Reported model')
    await close()
  }
  return {recent,row,recorded,unknown,active,paused,close,first,second,long}
}
test('Home opens actual receipt models for the same worker despite its current model',async({page,native})=>{
  const {recent,recorded,close,first,second,long}=await setup(page,native)
  await recorded(recent,'older-model',first,'Reported');await close()
  await recorded(recent,'later-model',second,'Reported');await close()
  const evidence=await recorded(recent,'long-model',long,'Reported')
  await wraps(evidence.getByText(long.words,{exact:true}));await close()
})
test('Home cannot attribute ambiguous or missing terminal model receipts',async({page,native})=>{
  const {recent,unknown}=await setup(page,native)
  await unknown(recent,'missing-model')
  await unknown(recent,'unconfirmed-model')
  await unknown(recent,'unknown-pending-model')
})
test('Queue opens selected and unknown models for active, away and paused jobs',async({page,native})=>{
  const {active,unknown,paused}=await setup(page,native)
  await visit(page,'Queue')
  const working=page.getByRole('table',{name:'Working now'})
  await active(working)
  await unknown(working,'away-model')
  await paused()
})
test('Queue opens reported receipts including long model labels at full width',async({page,native})=>{
  const {recorded,close,first,second,long}=await setup(page,native)
  await visit(page,'Queue')
  const done=page.getByRole('table',{name:'Done'})
  await recorded(done,'older-model',first,'Reported');await close()
  await recorded(done,'later-model',second,'Reported');await close()
  const wide=await recorded(done,'long-model',long,'Reported')
  await wraps(wide.getByText(long.words,{exact:true}));await close()
})
test('The smallest window opens the same selected, unknown and long receipt models',async({page,native})=>{
  await page.setViewportSize({width:585,height:900})
  const {row,recorded,unknown,active,paused,close,long}=await setup(page,native)
  await expect(page.getByRole('table',{name:'Recent work'})).toBeVisible()
  await expect(page.getByRole('button',{name:'Dismiss leader'})).toBeHidden()
  await visit(page,'Queue')
  const working=page.getByRole('table',{name:'Working now'}),done=page.getByRole('table',{name:'Done'})
  await expect.poll(()=>page.getByRole('main').evaluate(e=>e.clientWidth)).toBeLessThanOrEqual(560)
  await expect(row(working,'running-model').locator('td').nth(2)).toBeHidden()
  await active(working)
  await unknown(working,'away-model')
  await paused()
  const narrow=await recorded(done,'long-model',long,'Reported')
  await wraps(narrow.getByText(long.words,{exact:true}))
  const fits=await page.getByRole('dialog').evaluate(e=>e.scrollWidth<=e.clientWidth+1)
  expect(fits).toBe(true)
  await close()
})
