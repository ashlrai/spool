import { expect, type Locator } from '@playwright/test'
import { visit } from './app'
import { createFleet, test } from './native'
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

test('job models follow the call and receipt, not a later worker configuration',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','example')
  await native.trust()
  const first=model('Opus 5.6 extra high, fast','opus-5.6','claude','extra high',true)
  const second=model('Gemini 4 Neon low','gemini-4-neon-low','gemini','low')
  const current=model('Gemini 4 Neon high','gemini-4-neon-high','gemini','high')
  const selected=model('Gemini 4 Neon medium','gemini-4-neon-medium','gemini','medium')
  const long=model('Gemini 4 Neon '+ 'long'.repeat(24)+' medium','test-model-long','gemini','medium')
  const longText='Reported: '+long.words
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
  const result=(id:string)=>recent.getByRole('row').filter({hasText:id})
  await expect(result('older-model').getByText('Reported',{exact:true})).toBeVisible()
  await expect(result('older-model').getByText('Opus 5.6 extra high, fast',{exact:true})).toBeVisible()
  await expect(result('later-model').getByText('Reported',{exact:true})).toBeVisible()
  await expect(result('later-model').getByText('Gemini 4 Neon low',{exact:true})).toBeVisible()
  await expect(result('missing-model')).toContainText('Model unknown')
  await expect(result('unconfirmed-model')).toContainText('Model unknown')
  await expect(result('unknown-pending-model')).toContainText('Model unknown')
  await expect(recent).not.toContainText('Gemini 4 Neon high')
  await wraps(result('long-model').getByText(long.words,{exact:true}))

  await visit(page,'Queue')
  const running=page.getByRole('table',{name:'Working now'}).getByRole('row').filter({hasText:'running-model'})
  const wide=running.locator('td').nth(2),compact=running.locator('.jobModelCompact')
  await expect(wide).toBeVisible()
  await expect(compact).toBeHidden()
  await expect(wide.getByText('Gemini 4 Neon medium',{exact:true})).toBeVisible()
  await expect(wide.getByText('Selected',{exact:true})).toBeVisible()
  await expect(wide.locator('.inlineName > img[data-brand="antigravity"]')).toBeVisible()
  await expect(wide.locator('.modelLine img[data-brand="gemini"]')).toBeVisible()
  await expect(wide.getByText('Model unknown')).toBeVisible()
  await expect(running).not.toContainText('Opus 5.6 extra high, fast')
  await expect(running).not.toContainText('Gemini 4 Neon high')
  const away=page.getByRole('table',{name:'Working now'}).getByRole('row').filter({hasText:'away-model'})
  await expect(away.locator('td').nth(2).getByText('Model unknown')).toBeVisible()
  await expect(away).not.toContainText('Selected')
  await expect(away).not.toContainText('Reported')
  const paused=page.getByRole('row').filter({hasText:'paused-model'})
  await expect(paused).toContainText('Model unknown')
  await expect(paused).not.toContainText('Selected')
  await expect(paused).not.toContainText('Reported')
  const done=page.getByRole('table',{name:'Done'})
  const firstRow=done.getByRole('row').filter({hasText:'older-model'}).locator('td').nth(2)
  const secondRow=done.getByRole('row').filter({hasText:'later-model'}).locator('td').nth(2)
  await expect(firstRow.getByText('Reported',{exact:true})).toBeVisible()
  await expect(firstRow.getByText('Opus 5.6 extra high, fast',{exact:true})).toBeVisible()
  await expect(secondRow.getByText('Reported',{exact:true})).toBeVisible()
  await expect(secondRow.getByText('Gemini 4 Neon low',{exact:true})).toBeVisible()
  const longRow=done.getByRole('row').filter({hasText:'long-model'})
  const longWide=longRow.locator('td').nth(2)
  await wraps(longWide.getByText(long.words,{exact:true}))
  await expect(longWide.locator('.inlineName')).toHaveAttribute('title',new RegExp(longText))
  const wideFit=await longWide.locator('.inlineName').evaluate(e=>e.getBoundingClientRect().width<=e.closest('td')!.getBoundingClientRect().width)
  expect(wideFit).toBe(true)

  // At the supported smallest window the worker column is gone, but its model is not.
  await page.setViewportSize({width:585,height:900})
  await expect.poll(()=>page.getByRole('main').evaluate(e=>e.clientWidth)).toBeLessThanOrEqual(560)
  await expect(wide).toBeHidden()
  await expect(compact).toBeVisible()
  await expect(compact.getByText('Gemini 4 Neon medium',{exact:true})).toBeVisible()
  await expect(compact.getByText('Selected',{exact:true})).toBeVisible()
  await expect(compact.getByText('Model unknown')).toBeVisible()
  await expect(paused.locator('.jobModelCompact').getByText('Model unknown')).toBeVisible()
  await expect(away.locator('.jobModelCompact').getByText('Model unknown')).toBeVisible()
  await expect(longWide).toBeHidden()
  const narrowLabel=longRow.locator('.jobModelCompact').getByText(long.words,{exact:true})
  await wraps(narrowLabel)
})
