import { expect } from '@playwright/test'
import { visit } from './app'
import { createFleet, test } from './native'
import type { AnalyticsReport } from '../src/Analytics'
import type { Spending } from '../src/Spend'

type Native=Parameters<Parameters<typeof test>[2]>[0]['native']
type Page=Parameters<Parameters<typeof test>[2]>[0]['page']
/** One job that passed today, by the engine itself. Then the costs are what a test says. */
async function open(page:Page,native:Native,spend?:(own:Spending,days:number[])=>Partial<Spending>|undefined){
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','one')
  const {token}=await native.trust()
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await native.load(page,async(request,said)=>{
    if(request.op!=='analytics'||!spend)return said
    const r=said as AnalyticsReport, more=spend(r.spend!,r.trend.map(d=>d.day_start))
    return {...r,spend:more&&{...r.spend,...more}}
  })
  await visit(page,'Spend')
}
const rows=(page:Page,name:string)=>page.getByRole('table',{name}).locator('tbody tr')
const said=(page:Page)=>page.locator('.intro p').allTextContents()

test('work on your own computer has no bill, and is not called free',async({page,native})=>{
  await open(page,native)
  await expect(page.locator('.lead')).toHaveText('All on your own computers')
  await expect(page.locator('.intro p').last()).toContainText('No bill comes for it, but it takes memory, power and time.')
  // One day is no chart, and nothing has to be explained.
  await expect(page.getByRole('slider')).toHaveCount(0)
  await expect(page.locator('main')).not.toContainText('no price and')
  await page.getByRole('button',{name:'Accounts',exact:true}).click()
  await expect(rows(page,'Accounts')).toHaveCount(1)
})

test('list-price estimates by billing class are never one number, and what brought nothing is told',async({page,native})=>{
  const some={calls:9,finished:4,tokens:5e6}
  await open(page,native,(_,days)=>({
    total:{...some,calls:30,included_micro_usd:412_400_000,credit_micro_usd:5_250_000,paid_micro_usd:3_100_000,lost_micro_usd:63_000_000,
      per_finished_micro_usd:1_520_000,from_cache_bps:9240,unpriced_calls:3},
    per_landed_change:{included_micro_usd:2_300_000},
    models:[{...some,model:'claude-haiku-5-5',name:'Haiku 5.5',included_micro_usd:4_000,finished:0},{...some,model:'new-1',unpriced_calls:2},
      {...some,model:'claude-opus-5-6',name:'Opus 5.6 high',included_micro_usd:88_400_000,lost_micro_usd:10_000_000,per_finished_micro_usd:22_100_000,per_finished_added_lines:24,per_finished_removed_lines:3},
      {...some,model:'home',name:'Qwen'}],
    accounts:{lab:{...some,paid_micro_usd:3_100_000},gone:some}, jobs:{'model-qualification':some},
    unpriced:{'The tool told only a total.':{unpriced_calls:1},'The tool told nothing.':{unpriced_calls:2}},
    days:[{...some,day_start:days[1],included_micro_usd:40_000_000,lost_micro_usd:8_000_000},{...some,day_start:days[6],paid_micro_usd:3_100_000}],
  }))
  await expect(page.locator('.lead')).toHaveText('About $412, included in your plans')
  expect((await said(page))[1]).toMatch(/^For the work of .+, at published API prices, not a provider bill\. Also about \$5\.25 from credits and about \$3\.10 with API keys\.$/)
  await expect(page.locator('.summary p')).toHaveText(['Each job that passed$1.52','Each change that landed$2.30','Input from the cache92%'])
  await expect(page.locator('main')).toContainText('15% went into calls that brought nothing')
  // Days without work are in the chart too.
  const chart=page.getByRole('slider',{name:'Cost over time'})
  await expect(chart).toHaveAttribute('aria-valuemax','7')
  await expect(chart).toHaveAttribute('aria-valuetext',/, \$3\.10 brought something, \$0 for nothing$/)
  await chart.press('Home')
  await expect(chart).toHaveAttribute('aria-valuetext',/, \$0 brought something, \$0 for nothing$/)
  await chart.press('ArrowRight')
  await expect(chart).toHaveAttribute('aria-valuetext',/, \$32\.00 brought something, \$8\.00 for nothing$/)
  // The dearest first. No bill is not the same as an unknown price.
  await expect(rows(page,'Models')).toHaveText(['Opus 5.6 high$88.404$22.10$10.00+24 −3','Haiku 5.5<$0.010—$0—','new-1—4———','QwenLocal4———'])
  await expect(page.getByTitle('Opus 5.6 high (claude-opus-5-6)')).toBeVisible()
  await page.getByRole('button',{name:'Jobs',exact:true}).click()
  await expect(rows(page,'Jobs')).toHaveText(/^Model qualification/)
  // The number stands beside its bar.
  const [bar,number]=await page.locator('.barCell').first().locator('>*').evaluateAll(all=>all.map(e=>e.getBoundingClientRect()))
  expect(number.left).toBeGreaterThan(bar.right)
  await page.getByRole('button',{name:'Accounts',exact:true}).click()
  await expect(rows(page,'Accounts').first()).toContainText('lab')
  await expect(page.locator('main')).toContainText('3 of 30 calls have no price and are in no average. The tool told nothing (2). The tool told only a total (1).')
  // A phone shows the same without a page that scrolls sideways.
  await page.setViewportSize({width:320,height:800})
  expect(await page.locator('.tableWrap').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(2)
  const last=(await page.getByRole('button',{name:'Jobs',exact:true}).boundingBox())!
  expect(last.x+last.width).toBeLessThanOrEqual(320)
})

test('API-key pricing is still an estimate, and without a price the tokens speak',async({page,native})=>{
  let more:object={paid_micro_usd:3_100_000}
  const some={calls:2,finished:1,tokens:86_900_000}
  await open(page,native,(_,days)=>({total:{...some,...more},
    days:[{...some,day_start:days[5]},{...some,day_start:days[6]}],models:[{calls:1,model:'silent',unpriced_calls:1},{...some,model:'claude-opus-5-6',unpriced_calls:1}]}))
  await expect(page.locator('.lead')).toHaveText('About $3.10 with API keys')
  expect((await said(page))[1]).toMatch(/^For the work of .+, at published API prices, not a provider bill\.$/)
  // The largest sum is the answer.
  const refresh=page.getByRole('button',{name:'Refresh spend'})
  more={paid_micro_usd:3_100_000,included_micro_usd:1_200_000}
  await refresh.click()
  await expect(page.locator('.intro p').nth(1)).toHaveText(/, at published API prices, not a provider bill\. Also about \$1\.20, included in your plans\.$/)
  await expect(page.locator('.lead')).toHaveText('About $3.10 with API keys')
  more={unpriced_calls:2}
  await refresh.click()
  await expect(page.locator('.lead')).toHaveText('86.9M tokens, without a price')
  await expect(page.getByRole('slider',{name:'Tokens over time'})).toHaveAttribute('aria-valuetext',/, 86\.9M tokens$/)
  await expect(page.getByRole('columnheader')).toHaveText(['Model','Tokens','Passed','Lines of each'])
  await expect(rows(page,'Models')).toHaveText(['claude-opus-5-686.9M1—','silent—0—'])
})

test('without work, or with an engine that tells no costs, the page says so',async({page,native})=>{
  await open(page,native,()=>undefined)
  await expect(page.locator('main .empty')).toContainText('No agent worked in this period')
})
