import { expect } from '@playwright/test'
import { test, visit } from './app'
import { demo, offered } from './demo'
import type { Worker } from '../src/types'

test('execution declarations are kept apart from machine readings and only exact recent target probes match',async({page})=>{
  const now=offered.as_of,base={...offered.workers.devin,uses:null}
  const observation={state:'available',evidence:'worker_ready',checked_at:now-10}
  const vm:Worker={...base,peer:'studio',remote:true,billing:'credit',target:{kind:'vm',provider:'devin',accelerator:'gpu-example'},observation}
  const serverless:Worker={...base,billing:'api',target:{kind:'serverless',provider:'example'},observation:{...observation,checked_at:now-30}}
  const computer:Worker={...base,billing:'local',target:{kind:'computer',provider:'example'},observation:{...observation,checked_at:now+1}}
  const hosted:Worker={...offered.workers['claude-cloud'],observation:null}
  const off:Worker={...vm,off:true}
  await demo(page,{snapshot:{...offered,workers:{vm,serverless,computer,hosted,off,local:offered.workers.local}},compute:{version:1,pool_sha256:offered.pool_sha256,as_of:now,machines:{}}},now)
  await visit(page,'Compute')
  const section=page.getByRole('region',{name:'Execution targets'})
  const row=(name:string)=>section.getByRole('listitem').filter({has:page.getByText(name,{exact:true})})
  await expect(section.getByRole('listitem')).toHaveCount(5)
  await expect(row('vm')).toContainText('Recent target probe matched')
  await expect(row('vm')).toContainText('Launch host: studio')
  await expect(row('vm')).toContainText('Billing class: Credit')
  await expect(row('vm')).toContainText('Hardware request: gpu-example')
  await expect(row('vm').locator('small').first()).toHaveCSS('margin-top','4px')
  for(const name of ['serverless','computer','hosted'])await expect(row(name)).toContainText('Target unconfirmed')
  await expect(row('off')).toContainText('Off')
  await expect(section.getByText(/No CPU, memory, GPU allocation, price or remaining budget is inferred/)).toBeVisible()
  await expect(page.getByText('No computer was checked yet')).toBeVisible()
  await expect(section.getByText(/Local model/)).toHaveCount(0)
})
