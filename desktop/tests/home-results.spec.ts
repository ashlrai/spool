import {expect,test,visit} from './app'
import {calm,demo} from './demo'
import type {Job} from '../src/types'

const s=calm.snapshot,now=s.as_of
const sample=s.queue.jobs.find(j=>j.status==='verified')!
function result(id:string,status:string,at:number,more:Partial<Job>={}):Job{
  return {...sample,id,run:'q-'+id,status,updated_at:at,...more}
}

for(const [button,id,all] of [['Failed','recent-error','jobs'],['Verified','recent-change','changes']]){
  for(const width of [585,1440])test('Home opens only the '+button+' results it counted at '+width,async({page})=>{
    await page.setViewportSize({width,height:820})
    const left=width===585?now-3*3600:0, since=left||now-86400
    const jobs=[
      result('recent-change','verified',since),result('older-change','verified',since-1),
      result('recent-error','failed',now-60,{pool_sha256:'9'.repeat(64)}),result('older-error','failed',since-1),
      result('judge-main-test-2','verified',now-30),result('failed-review','held',now-20),
      result('failed-report','abandoned',now-10),
    ]
    await page.addInitScript(({now,left})=>{
      localStorage.setItem('spool.seen',JSON.stringify([now,left]))
      if(left)Object.assign(window,{spoolStood:{kept:{query:'unrelated','queue.filter':'Active','queue.earlier':false}}})
    },{now,left})
    await demo(page,{...calm,snapshot:{...s,queue:{...s.queue,jobs,away:[],counts:{verified:3,failed:2,held:1,abandoned:1}}}})
    const summary=page.locator('.summary'),rows=page.locator('table.jobs tbody tr')
    const windowName=left?'Since you left':'24 hours'
    await expect(summary).toContainText(windowName)
    await expect(summary).toContainText('Verified1Failed1')
    await summary.getByRole('button',{name:button}).click()
    await expect(rows).toHaveText([new RegExp(id)])
    await expect(page.getByRole('main')).toContainText(windowName)
    expect(await page.getByRole('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
    await page.reload()
    await expect(rows).toHaveText([new RegExp(id)])
    await page.getByRole('button',{name:'Show all '+all,exact:true}).press('Enter')
    await expect(rows).toHaveCount(all==='jobs'?7:2)
    if(all==='jobs')await expect(page.getByRole('table',{name:'Needs your review'})).toContainText('failed-review')
  })
}

test('a job that was split is one change, and only its own check can pass or fail',async({page})=>{
  const of=(whole:string):Partial<Job>=>({piece:{of:whole}})
  const jobs=[
    result('wide','verified',now-60),result('wide-s1','verified',now-90,of('wide')),result('wide-s2','verified',now-80,of('wide')),
    result('deep','failed',now-50),result('deep-s1','verified',now-95,of('deep')),result('deep-s2','failed',now-55,of('deep')),
  ]
  await demo(page,{snapshot:{...s,queue:{...s.queue,jobs,away:[],counts:{verified:1,failed:1}}}})
  const summary=page.locator('.summary'),rows=page.locator('table.jobs tbody tr button')
  await expect(summary).toContainText('Verified1Failed1')
  await summary.getByRole('button',{name:'Verified'}).click()
  await expect(page.getByText('1 change passed')).toBeVisible()
  await expect(rows).toHaveText([/wide/])
  await page.getByRole('button',{name:'Show all changes',exact:true}).click()
  await expect(rows).toHaveText([/wide/])
  await visit(page,'Queue')
  // Each piece has its own line there, since an agent worked on it.
  await expect(rows).toHaveCount(6)
  await expect(page.getByText('1 job verified, 1 failed')).toBeVisible()
  // The list that a later start shows before the engine answers knows the pieces too.
  await expect.poll(()=>page.evaluate(()=>JSON.parse(localStorage.getItem('spool.last')??'null')?.snapshot.queue.jobs
    .filter((j:Job)=>j.piece).length)).toBe(4)
})

test('the queue hides earlier jobs again after a look at what failed',async({page})=>{
  const before={pool_sha256:'9'.repeat(64)}
  const jobs=[result('new-pass','verified',now-600),result('old-fail','failed',now-400,before),result('older-pass','verified',now-9*86400,before)]
  await demo(page,{snapshot:{...s,queue:{...s.queue,jobs,away:[],counts:{verified:1}}}})
  const nav=(name:string)=>page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name,exact:true})
  const rows=page.locator('table.jobs tbody tr'),earlier=page.getByLabel('Earlier jobs')
  await page.locator('.summary').getByRole('button',{name:'Failed'}).click()
  await expect(earlier).toBeChecked()
  await expect(rows).toHaveText([/old-fail/])
  await nav('Work').click()
  await expect(earlier).not.toBeChecked()
  await expect(rows).toHaveText([/new-pass/])
  // All jobs are what this one asks for.
  await nav('Home').click()
  await page.locator('.summary').getByRole('button',{name:'Failed'}).click()
  await page.getByRole('button',{name:'Show all jobs',exact:true}).click()
  await expect(earlier).toBeChecked()
  await expect(rows).toHaveCount(3)
})

test('an empty Home count offers the wider list without suggesting that the queue is empty',async({page})=>{
  const jobs=[result('older-error','failed',now-86401)]
  await demo(page,{snapshot:{...s,queue:{...s.queue,jobs,away:[],counts:{failed:1}}}})
  const failed=page.locator('.summary').getByRole('button',{name:'Failed'})
  await expect(failed).toContainText('Failed0')
  await failed.click()
  await expect(page.getByText('0 jobs failed')).toBeVisible()
  await expect(page.locator('table.jobs tbody tr')).toHaveCount(0)
  await expect(page.getByText('No jobs here')).toHaveCount(0)
  await page.getByRole('button',{name:'Show all jobs'}).click()
  await expect(page.getByRole('table',{name:'Done'})).toContainText('older-error')
})
