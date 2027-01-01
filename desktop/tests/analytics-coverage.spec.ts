import {expect,test} from './app'
import {demo,snapshot} from './demo'
import type {AnalyticsReport} from '../src/Analytics'

const none:AnalyticsReport['workload']={
  runs:0,reader_runs:0,writer_runs:0,calls:0,writer_calls:0,reader_calls:0,replies:0,checks:0,verified:0,units:0,
  previous_calls:0,handoffs:0,handoffs_in:0,handoffs_out:0,quota_pauses:0,rejected:0,uncertain:0,
  tokens:0,token_samples:0,latency_samples:0,p50_ms:null,p95_ms:null,
}
function emptyReport():AnalyticsReport{
  const {as_of,pool_sha256}=snapshot,days=7,since=(Math.floor(as_of/86400)-days+1)*86400
  return {version:1,pool_sha256,days,since,as_of,workload:none,current:none,previous:none,lead:none,
    trend:Array.from({length:days},(_,i)=>({...none,day_start:since+i*86400})),workers:{},groups:{},models:{},
    coverage:{records:0,unreadable:0,truncated:false,ungrouped_calls:0,unmodeled_calls:0,unattributed_units:0}}
}

for(const {width,unreadable,truncated,warning} of [
  {width:1440,unreadable:2,truncated:false,warning:'2 records could not be read.'},
  {width:585,unreadable:0,truncated:true,warning:'the oldest work is missing.'},
])test('Insights separates missing job data from an idle period at '+width,async({page})=>{
  await page.setViewportSize({width,height:800})
  const analytics=emptyReport()
  Object.assign(analytics.coverage,{unreadable,truncated})
  await demo(page,{analytics})
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Insights'}).press('Enter')
  const view=page.locator('.analytics'),lead=view.locator('.lead')
  await expect(view.getByRole('status')).toContainText(warning)
  await expect(lead).toHaveText('Job activity is unknown')
  await expect(lead).toBeInViewport({ratio:1})
  await expect(view.locator('.empty')).toContainText('Refresh Analytics or choose another period.')
  await expect(view).not.toContainText(/Nothing was done|add a job/)
  Object.assign(analytics.coverage,{unreadable:0,truncated:false})
  await view.getByRole('button',{name:'Refresh analytics'}).click()
  await expect(lead).toHaveText('No job was worked on')
  await expect(view.locator('.empty')).toContainText('Nothing was done in this period')
  await expect(view.getByRole('status')).toHaveCount(0)
})

test('Insights shows how many job calls reported tokens, independently of passes and units',async({page})=>{
  await page.setViewportSize({width:585,height:800})
  const analytics=emptyReport()
  const work={...analytics.trend[6],runs:1,writer_runs:1,calls:2,writer_calls:2,replies:1,rejected:1,checks:1,
    verified:1,units:7,tokens:60,token_samples:1}
  analytics.trend[6]=work
  analytics.workload=analytics.current=analytics.workers.opus=work
  analytics.lead={...none,runs:1,writer_runs:1,calls:1,writer_calls:1,replies:1,units:1,tokens:900,token_samples:1}
  Object.assign(analytics.coverage,{records:2,ungrouped_calls:2,unmodeled_calls:2})
  await demo(page,{analytics})
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Insights'}).press('Enter')
  const view=page.locator('.analytics'),tokens=view.locator('.intro p').filter({hasText:/token/i})
  const refresh=view.getByRole('button',{name:'Refresh analytics'})
  await expect(view.locator('.anResults .figure')).toHaveText(['1of 1','7units'])
  await expect(tokens).toHaveText('60 tokens reported by 1 of 2 recorded job calls. The period total is unknown.')
  // The rejected call also reported 100 tokens.
  Object.assign(work,{tokens:160,token_samples:2})
  await refresh.click()
  await expect(tokens).toHaveText('160 tokens reported by 2 of 2 recorded job calls.')
  await expect(tokens).toBeInViewport({ratio:1})
  await page.setViewportSize({width:1440,height:930})
  analytics.coverage.unreadable=1
  await refresh.click()
  await expect(tokens).toHaveText('160 tokens reported by 2 of 2 recorded job calls. The period total is unknown.')
  analytics.coverage.unreadable=0
  Object.assign(work,{tokens:0,token_samples:0})
  await refresh.click()
  await expect(tokens).toHaveText('No token counts for 2 recorded job calls. The period total is unknown.')
  await expect(view.locator('.anResults .figure')).toHaveText(['1of 1','7units'])
})
