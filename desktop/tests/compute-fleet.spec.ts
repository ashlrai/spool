import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { test, visit } from './app'
import { demo, offered } from './demo'
import type { ComputeReport, ComputeSample } from '../src/Compute'

const now=offered.as_of
const pictures=process.env.SPOOL_PICTURES
const sample=(at:number,busy=4100):ComputeSample=>({
  version:1,platform:'macos',observed_at:at,sample_ms:1000,cpu_threads:12,cpu_busy_bps:busy,load_1m:2.5,
  ram_total_bytes:16*2**30,ram_available_bytes:8*2**30,compressed_bytes:null,disk_free_bytes:4*2**30,
  disk_available_bytes:40*2**30,disk_total_bytes:100*2**30,swap_total_bytes:0,swap_used_bytes:0,swap_in_bytes_per_sec:null,swap_out_bytes_per_sec:null,
  commit_limit_bytes:null,commit_used_bytes:null,memory_pressure:'normal',pressure:'normal',
})
const machine=(more:Record<string,unknown>={},at=now)=>({
  sample:sample(at),fresh:true,scan_failed:false,workers:[],trend:[],...more,
})
const report=(machines:ComputeReport['machines'],as_of=now):ComputeReport=>({
  version:1,pool_sha256:offered.pool_sha256,as_of,machines,
})
const shot=async(page:Page,name:string)=>{
  if(!pictures)return
  mkdirSync(pictures,{recursive:true})
  for(const theme of ['light','dark'] as const){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme;document.documentElement.dataset.shade=''},theme)
    await page.screenshot({path:join(pictures,name+'-'+theme+'.png'),fullPage:true,animations:'disabled'})
  }
}

test('Compute shows what each computer does, what it can take, and what moved in the last hour',async({page})=>{
  const data=report({
    local:machine({does:'checks and builds on 6 cores',could_take:'8 cores'}),
    studio:machine({does:'2 runs from here',could_take:'3 cores',last_hour:'2 checks and 1 proof in 18m'},now),
    cedar:machine({does:'nothing from here',could_take:'nothing, it is busy',last_hour:'nothing'}),
  })
  await demo(page,{compute:data},now)
  await visit(page,'Compute')
  const rows=page.getByRole('region',{name:'Computers'}).locator('.computeMachine')
  await expect(rows).toHaveCount(3)
  const row=(name:string)=>rows.filter({has:page.getByText(name,{exact:true})})
  await expect(row('This computer')).toContainText('41%')
  await expect(row('This computer')).toContainText('Does: checks and builds on 6 cores')
  await expect(row('This computer')).toContainText('Checks and builds could take: 8 cores')
  await expect(row('This computer')).toContainText('Last hour: Unknown')
  await expect(row('studio')).toContainText('Does: 2 runs from here')
  await expect(row('studio')).toContainText('Checks and builds could take: 3 cores')
  await expect(row('studio')).toContainText('Last hour: 2 checks and 1 proof in 18m')
  await expect(row('cedar')).toContainText('Does: nothing from here')
  await expect(row('cedar')).toContainText('Checks and builds could take: nothing, it is busy')
  await expect(row('cedar')).toContainText('Last hour: nothing')
  await expect(row('studio')).toHaveAccessibleName(/CPU busy 41%.*Does: 2 runs from here.*Checks and builds could take: 3 cores.*Last hour: 2 checks and 1 proof in 18m/)
  await shot(page,'compute-fleet')
})

test('Compute keeps one row when only one computer is shown',async({page})=>{
  await demo(page,{compute:report({
    local:machine({does:'nothing',could_take:'nothing, all it may use are busy'}),
  })},now)
  await visit(page,'Compute')
  const rows=page.getByRole('region',{name:'Computers'}).locator('.computeMachine')
  await expect(rows).toHaveCount(1)
  await expect(rows).toContainText('41%')
  await expect(rows).toContainText('Does: nothing')
  await expect(rows).toContainText('Checks and builds could take: nothing, all it may use are busy')
  await expect(rows).toContainText('Last hour: Unknown')
  await expect(page.getByRole('region',{name:'This computer details'})).toBeVisible()
  await shot(page,'compute-fleet-one')
})

test('Compute hides stale or missing transferred work as unknown',async({page})=>{
  let failed=false
  const data=report({
    local:machine({does:'checks and builds on 6 cores',could_take:'8 cores'}),
    missing:machine({does:'2 runs from here',could_take:'3 cores'}),
    blank:machine({does:'  ',could_take:'',last_hour:null}),
    old:machine({does:'1 run from here',could_take:'4 cores',last_hour:'1 check in 2m'},now-46),
    future:machine({does:'1 run from here',could_take:'4 cores',last_hour:'1 proof in 3m'},now+1),
    failed:{...machine({does:'1 run from here',could_take:'4 cores',last_hour:'1 check in 2m'}),scan_failed:true},
    unconfirmed:{...machine({does:'1 run from here',could_take:'4 cores',last_hour:'1 check in 2m'}),fresh:false},
  })
  await demo(page,{get compute(){if(failed)throw Error('Synthetic read failure');return data}},now)
  await visit(page,'Compute')
  const rows=page.getByRole('region',{name:'Computers'}).locator('.computeMachine')
  const unknown=rows.filter({has:page.getByText('Does: Unknown',{exact:true})})
  await expect(unknown).toHaveCount(5)
  await expect(rows.filter({has:page.getByText('Last hour: Unknown',{exact:true})})).toHaveCount(7)
  await expect(rows.getByText('Does: 1 run from here',{exact:true})).toHaveCount(0)
  await expect(rows.getByText('Last hour: 1 check in 2m',{exact:true})).toHaveCount(0)
  await expect(rows.getByText('Does: checks and builds on 6 cores',{exact:true})).toHaveCount(1)
  failed=true
  await page.getByRole('button',{name:'Check computers'}).click()
  await expect(page.getByRole('alert')).toContainText('Synthetic read failure')
  await expect(unknown).toHaveCount(7)
})
