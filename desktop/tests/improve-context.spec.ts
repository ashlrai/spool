import {expect,test,visit} from './app'
import {demo} from './demo'

const now=Math.floor(Date.now()/1000)
const job='improve-main-ship-1'
const why='Input too large on every considered route: writer minimum request 426911 bytes, largest rejected limit 393216 bytes. Split into smaller jobs with the same checks.'
const guidance='The request is frozen and still reserves its area. A running improvement loop reads its program once. A narrower program only affects new requests; review the old job and preserve its checks and intent before replacing it.'
const report={version:1,pool_sha256:'b'.repeat(64),as_of:now,paused:false,running:true,waiting:0,branch:'spool/improve',
  landed:0,refused:0,nothing:0,broke:0,overtaken:0,granted_units:2,lines:0,
  open:[{job,area:'ship',angle:'idea',at:now,state:'writing'}],landings:[],refusals:[],workers:[],
  areas:[{id:'ship',landed:0,closed:0,resting:false}],delivery:{stage:'checking',why:'Checks running'},trouble:null}

test('Improve names a frozen oversized request without saying delivery stopped',async({page})=>{
  await demo(page,{improve:{...report,blocked_context:[{job,area:'ship',why,guidance,observed_at:now}]}},now)
  await visit(page,'Improve')
  const holds=page.locator('.imHolds')
  await expect(holds).toContainText(job)
  await expect(holds).toContainText(why)
  await expect(holds).toContainText(guidance)
  await expect(holds).not.toContainText('Nothing goes out to GitHub')
  await expect(holds.getByRole('button',{name:/Retry|Cancel|Replace/})).toHaveCount(0)
})

test('unknown or absent context evidence is not called an oversized request',async({page})=>{
  await demo(page,{improve:{...report,blocked_context:null}},now)
  await visit(page,'Improve')
  await expect(page.getByRole('heading',{name:'Improve',exact:true})).toBeVisible()
  await expect(page.locator('.imHolds')).not.toContainText('Input too large')
  await expect(page.locator('.imHolds')).not.toContainText('The request is frozen')
})

test('Improve separates a blocked request from active writing',async({page})=>{
  await demo(page,{improve:{...report,open:[{...report.open[0],queue_status:'blocked',
    why:'No eligible route at the last queue reading.'}],blocked_context:[]}},now)
  await visit(page,'Improve')
  const flow=page.getByRole('list',{name:'The way of a change'})
  await expect(flow.getByRole('listitem').filter({hasText:'Being written'})).toContainText('0')
  await expect(page.locator('.imHolds')).toContainText('1 request waiting for an eligible route')
  await expect(page.locator('.imHolds')).not.toContainText('Input too large')
})

const area=(id:string,more={})=>({id,landed:0,closed:0,resting:true,missing:null,...more})
const failing='The test command fails without a change.'

test('Improve says that tests fail without a change, and not that nothing new was found',async({page})=>{
  await demo(page,{improve:{...report,open:[],areas:[area('ship',{failing}),area('mean',{failing})]}},now)
  await visit(page,'Improve')
  const holds=page.locator('.imHolds')
  await expect(holds).toContainText('The tests of 2 areas fail without a change. Until they pass, no agent is asked for anything there, and an idea waits too.')
  await expect(holds).not.toContainText('no question found anything new')
  await expect(page.getByRole('region',{name:'Areas'}).getByRole('listitem').first()).toContainText('Waits until its tests pass without a change')
})

test('Improve tells areas that rest from those that wait for a file',async({page})=>{
  const answers={improve:{...report,open:[],areas:[area('ship',{missing:'src/gone.py'}),area('mean')]}}
  await demo(page,answers,now)
  await visit(page,'Improve')
  const holds=page.locator('.imHolds')
  await expect(holds).toContainText('Every other area rests, because no question found anything new.')
  answers.improve.areas.pop()
  await page.reload()
  await visit(page,'Improve')
  await expect(holds).toContainText('Every area waits for a file that the project does not have.')
  await expect(holds).not.toContainText('no question found anything new')
})

test('Improve says that dependency repairs are at work and how many wait for their turn',async({page})=>{
  const answers={improve:{...report,dependency_repairs:{now:'npm in desktop',since:now-12*60,waiting:5} as object}}
  await demo(page,answers,now)
  await visit(page,'Improve')
  const holds=page.locator('.imHolds')
  await expect(holds).toContainText('Dependency repairs are being tested: npm in desktop, for 12m.')
  await expect(holds).toContainText('5 dependency repairs have not been tested yet')
  answers.improve={...report,dependency_repairs:{waiting:1}}
  await page.reload()
  await visit(page,'Improve')
  await expect(holds).toContainText('1 dependency repair has not been tested yet')
  await expect(holds).not.toContainText('being tested')
})

test('what is typed while an idea is sent stays',async({page})=>{
  let release=(_:typeof report)=>{}
  await demo(page,{improve:report,improveIdea:new Promise(resolve=>{release=resolve})},now)
  await visit(page,'Improve')
  const idea=page.getByLabel('Idea')
  await idea.fill('The first idea')
  await page.getByRole('button',{name:'Put this idea first'}).click()
  await expect(page.getByRole('button',{name:'Put this idea first'})).toBeDisabled()
  await idea.fill('The second idea')
  release(report)
  await expect(page.getByRole('button',{name:'Put this idea first'})).toBeEnabled()
  await expect(idea).toHaveValue('The second idea')
})
