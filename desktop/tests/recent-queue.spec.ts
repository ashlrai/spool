import {expect,test} from './app'
import {calm,demo} from './demo'

const now=1_790_000_000
const oldJob={...calm.snapshot.queue.jobs[0],id:'old-queue-job',status:'verified',updated_at:now-2*86400,calling:undefined}
const snapshot={...calm.snapshot,queue:{...calm.snapshot.queue,jobs:[oldJob],away:[],counts:{verified:1,running:0}}}
const improve={version:1,pool_sha256:snapshot.pool_sha256,as_of:now,paused:false,running:false,waiting:0,
  landed:1,refused:0,nothing:0,broke:0,overtaken:0,granted_units:1,lines:1,open:[],refusals:[],workers:[],areas:[],
  landings:[{job:'new-landed-job',title:'New independent landing',area:'home',angle:'tests',state:'landed',at:now-60,by:'opus',commit:'a1b2c3d4e5f6',fault:'A later review found a fault.'}],delivery:{}}

test('Home distinguishes queue results from newer recorded landed changes',async({page})=>{
  await demo(page,{snapshot,improve},now)
  const results=page.getByRole('table',{name:'Recent work'})
  await expect(results).toContainText('old-queue-job')
  await expect(page.getByText('Queue results.',{exact:false})).toBeVisible()
  await expect(results).not.toContainText('New independent landing')
  await page.getByRole('button',{name:'See landed changes'}).click()
  const landings=page.getByRole('region',{name:'Landed',exact:true})
  await expect(landings).toContainText('New independent landing')
  await expect(landings).toContainText('Fault found')
  await expect(landings).not.toContainText('old-queue-job')
})
