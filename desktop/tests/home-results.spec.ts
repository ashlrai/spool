import {expect,test} from './app'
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
