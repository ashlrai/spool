import { expect } from '@playwright/test'
import { test, visit } from './app'
import { demo, offered } from './demo'
import type { ComputeReport, ComputeSample } from '../src/Compute'

const now=offered.as_of
const sample=(at:number):ComputeSample=>({
  version:1,platform:'macos',observed_at:at,sample_ms:1000,cpu_threads:12,cpu_busy_bps:0,load_1m:0,
  ram_total_bytes:16*2**30,ram_available_bytes:8*2**30,compressed_bytes:null,disk_free_bytes:4*2**30,
  disk_total_bytes:100*2**30,swap_total_bytes:0,swap_used_bytes:0,swap_in_bytes_per_sec:null,swap_out_bytes_per_sec:null,
  commit_limit_bytes:null,commit_used_bytes:null,memory_pressure:'normal',pressure:'normal',
})
const machine=(could_take:string|null,at=now)=>({
  sample:sample(at),fresh:true,scan_failed:false,workers:[],trend:[],could_take,
})
const report=(machines:ComputeReport['machines'],as_of=now):ComputeReport=>({
  version:1,pool_sha256:offered.pool_sha256,as_of,machines,
})
const capacity='Checks and builds could take: '

test('Compute shows engine check/build estimates apart from pressure and hides stale evidence',async({page})=>{
  let failed=false
  const data=report({
    local:machine('5 cores'),studio:machine('nothing, it runs on its battery'),
    excluded:machine('nothing, `checks` in the pool does not name it'),
    old:machine('71 cores',now-46),future:machine('72 cores',now+1),
    failed:{...machine('73 cores'),scan_failed:true},missing:machine(null),
    unconfirmed:{...machine('74 cores'),fresh:false},
  })
  await demo(page,{get compute(){if(failed)throw Error('Synthetic read failure');return data}},now)
  await visit(page,'Compute')
  const rows=page.getByRole('region',{name:'Computers'}).locator('.computeMachine')
  const cap=(label:string)=>rows.filter({has:page.getByText(capacity+label,{exact:true})})
  await expect(cap('5 cores')).toHaveCount(1)
  await expect(cap('nothing, it runs on its battery')).toHaveCount(1)
  await expect(cap('nothing, it runs on its battery')).toHaveAccessibleName(/Normal.*Checks and builds could take: nothing, it runs on its battery/)
  await expect(cap('nothing, `checks` in the pool does not name it')).toHaveCount(1)
  await expect(cap('Unknown')).toHaveCount(5)
  for(const n of ['71','72','73','74'])await expect(rows.getByText(capacity+n+' cores',{exact:true})).toHaveCount(0)
  await cap('nothing, it runs on its battery').focus()
  await page.keyboard.press('Enter')
  await expect(cap('nothing, it runs on its battery')).toHaveAttribute('aria-pressed','true')
  await page.getByRole('button',{name:'Close leader'}).click()
  await page.setViewportSize({width:560,height:900})
  const fits=await cap('nothing, it runs on its battery').locator('.computeCapacity').evaluate(el=>{
    const r=el.getBoundingClientRect(),button=el.closest('button')!.getBoundingClientRect()
    return el.scrollWidth<=el.clientWidth+1&&el.scrollHeight<=el.clientHeight+1&&r.left>=button.left-1&&r.right<=button.right+1
  })
  expect(fits).toBe(true)
  failed=true
  await page.getByRole('button',{name:'Check computers'}).click()
  await expect(page.getByRole('alert')).toContainText('Synthetic read failure')
  await expect(cap('Unknown')).toHaveCount(8)
})

test('Compute single-host detail requires a current report as well as sample',async({page})=>{
  let current=false
  await demo(page,{get compute(){return report({local:machine('5 cores')},current?now:now-46)}},now)
  await visit(page,'Compute')
  await expect(page.getByText(capacity+'Unknown',{exact:true})).toBeVisible()
  current=true
  await page.getByRole('button',{name:'Check computers'}).click()
  await expect(page.getByText(capacity+'5 cores',{exact:true})).toBeVisible()
})
