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
