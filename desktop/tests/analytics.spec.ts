import { expect } from '@playwright/test'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { visit } from './app'
import { createFleet, test } from './native'
import type { AnalyticsReport } from '../src/Analytics'
import type { TraceSummary } from '../src/types'

const DAY=86400
/** One job that passed today, by the engine itself. */
async function job(native:Parameters<Parameters<typeof test>[2]>[0]['native']){
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','one')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
}
const day=(at:number)=>new Date(at*1000).toLocaleDateString(undefined,{month:'short',day:'numeric',timeZone:'UTC'})

test('a first day says what came out, without a chart that repeats it',async({page,native})=>{
  await job(native)
  await native.load(page)
  await visit(page,'Analytics')
  const passed=page.locator('.anResults section',{hasText:'Jobs that passed'}), costs=page.locator('.anResults section',{hasText:'What one of them costs'})
  await expect(page.locator('.lead')).toHaveText('100% of the jobs passed')
  await expect(passed.locator('.figure')).toHaveText('1of 1')
  await expect(page.locator('.intro')).toContainText(/There is nothing before \w+ \d+ in this period to compare it with\./)
  await expect(costs.locator('.figure')).toHaveText('1unit')
  await expect(page.getByRole('slider')).toHaveCount(0)
  await expect(page.locator('.anCompare')).toContainText('Local model brought 1 of 1 job through the check.')
  await expect(page.locator('.anWay')).toHaveCount(0)
  await page.getByLabel('Period').selectOption('1')
  await expect(page.locator('.intro')).toContainText('Choose a longer period to see whether it gets better.')
})

test('a job that waits because its agent broke off is one of the jobs, and its try costs',async({page,native})=>{
  await job(native)
  writeFileSync(join(native.root,'stopped'),'')
  native.cli('queue','add','mission.json','--id','two')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await native.load(page)
  await visit(page,'Analytics')
  await expect(page.locator('.lead')).toHaveText('50% of the jobs passed')
  await expect(page.locator('.anResults .figure')).toHaveText(['1of 2','2units'])
  await expect(page.locator('main')).not.toContainText('could not be read')
})

test('it says who delivers, what a job costs and whether both get better',async({page,native})=>{
  await job(native)
  let first=0
  await native.load(page,async(request,said)=>{
    if(request.op!=='analytics')return said
    const r=said as AnalyticsReport, one=r.workload, days=[[10,4,20],[0,0,0],[10,6,20],[10,5,20],[10,8,12],[10,9,12],[10,10,12]]
    first=r.trend[0].day_start
    const stats=(writer_runs:number,verified:number,units:number)=>({...one,runs:writer_runs,writer_runs,verified,units,calls:units})
    return {...r,trend:days.map(([jobs,ok,units],i)=>({...stats(jobs,ok,units),day_start:first+i*DAY})),workload:stats(60,42,96),
      workers:{agy:stats(40,25,70),claude:stats(18,15,20),local:stats(2,2,6)}}
  })
  await visit(page,'Analytics')
  const [passed,costs]=[page.locator('.anResults section').first(),page.locator('.anResults section').last()]
  await expect(page.locator('.lead')).toHaveText('70% of the jobs passed') // From here on the first day is known.
  await expect(page.locator('.intro')).toContainText('Since '+day(first+4*DAY)+' it is 90%, before that it was 50%.')
  await expect(passed.locator('.figure')).toHaveText('42of 60')
  await expect(costs).toContainText('Since '+day(first+4*DAY)+' it is 1.3, before that it was 4.')
  await expect(page.locator('.anCompare')).toContainText('Antigravity brought 25 of 42 jobs through the check. Claude passed most often, with 83% of its jobs.')
  // Every number of a chart is there for a keyboard and a screen reader.
  const chart=page.getByRole('slider',{name:'Writer-job days and recorded passes'})
  await expect(chart).toHaveAttribute('aria-valuetext',day(first+6*DAY)+', 10 recorded passes, 0 other writer-job days')
  await chart.press('Home')
  await expect(chart).toHaveAttribute('aria-valuetext',day(first)+', 4 recorded passes, 6 other writer-job days')
  await expect(passed.locator('.barsSay')).toHaveText(day(first)+'4 recorded passes6 other writer-job days')
  await page.getByRole('slider',{name:'Units for each job that passed over time'}).press('Home')
  await expect(costs.locator('.barsSay')).toHaveText(day(first)+'5 units for each')
  const rows=page.getByRole('table',{name:'Workers'}).locator('tbody tr')
  await expect(rows).toHaveText([/Antigravity.*25.*63% of 40.*2\.8/,/Claude.*15.*83% of 18.*1\.3/,/Local model.*2.*100% of 2.*3/])
  // The cheapest comes first.
  await page.getByRole('button',{name:'Units for each'}).click()
  await expect(rows.first()).toContainText('Claude')
  await page.getByRole('button',{name:'Details for Claude'}).click()
  await expect(page.locator('.anDetails')).toContainText('Usual answer')
  // On a narrow page, such as with larger text, all of it fits and the days do not run into each other.
  await page.setViewportSize({width:480,height:800})
  expect(await page.locator('.anCompare .tableWrap').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  await expect(passed.locator('.barsTicks span:visible')).toHaveText([0,2,4,6].map(i=>day(first+i*DAY)))
})

test('a job spanning UTC days is one verified job but more than one writer-job day',async({page,native})=>{
  await job(native)
  await native.load(page,async(request,said)=>{
    if(request.op!=='analytics'||request.days!==365)return said
    const r=said as AnalyticsReport, blank={...r.workload,runs:0,writer_runs:0,verified:0,calls:0,units:0}
    const work=r.trend.length-2
    return {...r,trend:r.trend.map((d,i)=>({...blank,day_start:d.day_start,
      ...(i===work?{runs:1,writer_runs:1,calls:1,units:1}:i===work+1?{runs:1,writer_runs:1,verified:1,calls:1,units:1}:{})})),
      workload:{...r.workload,runs:1,writer_runs:1,verified:1,calls:2,units:2}}
  })
  await visit(page,'Analytics')
  await page.getByLabel('Period').selectOption('365')
  const passed=page.locator('.anResults section').first()
  await expect(page.locator('.intro')).toContainText('Some jobs span days, so daily counts cannot be compared as distinct-job pass rates.')
  await expect(page.locator('.lead')).toHaveText('100% of the jobs passed')
  await expect(passed.locator('.figure')).toHaveText('1of 1')
  await expect(passed).toContainText('not that it was merged or released')
  await expect(passed).toContainText('other writer-job days do not mean failed checks')
  const chart=page.getByRole('slider',{name:'Writer-job days and recorded passes'})
  await chart.press('End')
  await expect(chart).toHaveAttribute('aria-valuetext',/1 recorded pass, 1 other writer-job day$/)
  await chart.press('Home')
  await expect(chart).toHaveAttribute('aria-valuetext',/0 recorded passes, 0 other writer-job days$/)
})

test('the page stays while another period loads',async({page,native})=>{
  await job(native)
  let go=()=>{}
  const wait=new Promise<void>(done=>{go=done})
  await native.load(page,async(request,said)=>{if(request.op==='analytics'&&request.days===30)await wait;return said})
  await visit(page,'Analytics')
  const rows=page.getByRole('table',{name:'Workers'}).locator('tbody tr')
  await expect(rows).toHaveCount(1)
  const period=page.getByLabel('Period')
  await period.focus()
  await period.selectOption('30')
  await expect(page.locator('.analytics')).toHaveAttribute('aria-busy','true')
  await expect(rows).toHaveCount(1)
  await expect(period).toBeFocused()
  go()
  await expect(page.locator('.analytics')).toHaveAttribute('aria-busy','false')
  await expect(rows).toHaveCount(1)
})

test('one look tells how long a change takes and what of it takes longest',async({page,native})=>{
  await job(native)
  const says='A change takes 4 min from the idea to main. The longest part is waiting for an agent with room, 2 min.'
  const places='The places of the agents were at work for 37% of the 9h 12m that the queue ran in the last day. Most of the rest, 31%: no job was waiting.'
  await native.load(page,async(request,said)=>{
    if(request.op!=='analytics')return said
    return {...said as AnalyticsReport,way:{says,from:'The average of 12 changes in the last day',longest:'place',parts:[
      {part:'idea',what:'waiting for its turn',share_bps:2500,mean_ms:60_000,slowest:[{job:'one',ms:90_000}]},
      {part:'place',what:'waiting for an agent with room',share_bps:5000,mean_ms:120_000,slowest:[{job:'one',ms:180_000}]},
      {part:'agent',what:'the work of its agent',share_bps:2500,mean_ms:60_000,slowest:[{job:'one',ms:80_000}]},
    ]},places:{says:places}}
  })
  await visit(page,'Analytics')
  const way=page.locator('.anWay')
  await expect(way.getByRole('heading',{name:'How long a change takes'})).toBeVisible()
  await expect(way.locator('.anWaySays')).toHaveText(says)
  await expect(way.locator('.caption')).toContainText('The average of 12 changes in the last day.')
  await expect(way.locator('.caption')).toContainText(places)
  const bar=way.locator('.anWayBar i')
  await expect(bar).toHaveCount(3)
  await expect(way.locator('.anWayBar .anWayMost')).toHaveCount(1)
  const colors=await bar.evaluateAll(all=>all.map(e=>getComputedStyle(e).backgroundColor))
  expect(colors[1]).not.toBe(colors[0])
  expect(colors[0]).toBe(colors[2])
  await expect(way.locator('details').first()).toContainText('Waiting for an agent with room')
  await way.locator('summary').first().click()
  await expect(way.getByRole('list',{name:'Waited longest'})).toContainText('3m')
  await way.getByRole('button',{name:/One|one/}).click()
  const sheet=page.getByRole('dialog')
  await expect(sheet.getByRole('button',{name:'Trace'})).toHaveAttribute('aria-pressed','true')
})

test('where time goes says who lost the most of it, whatever a worker is called',async({page,native})=>{
  await job(native)
  await native.load(page,async(request,said)=>{
    if(request.op!=='traceSummary')return said
    const spent=(ms:number)=>({calls:3,traced:3,ms,time:{thinking:ms},untold_ms:0}), lost=(worker:string,kind:TraceSummary['waste'][number]['kind'],ms:number)=>({kind,worker,target:null,count:1,ms,runs:[]})
    return {...said as TraceSummary,runs:3,workers:{agy:spent(240_000),constructor:spent(120_000)},
      waste:[lost('agy','reread',100_000),lost('constructor','no_answer',50_000),lost('constructor','failed_check',40_000),lost('agy','bad_answer',30_000)]} satisfies TraceSummary
  })
  await visit(page,'Analytics')
  await expect(page.locator('main')).toContainText('2m of 6m went into calls without a useful answer and changes that failed the checks. constructor lost the most, 1m 30s of its 2m.')
})
