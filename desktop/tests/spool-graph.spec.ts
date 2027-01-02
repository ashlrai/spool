import { expect, test, visit } from './app'
import { calm, demo } from './demo'
import type { Activity, ActivityCall, ActivityRun } from '../src/types'

const at=1_790_000_000
const call=(worker:string,start:number,end:number|null):ActivityCall=>({worker,role:'writer',step:1,start,end,
  elapsed_ms:end===null?null:(end-start)*1000,notes:0,outcome:end===null?'working':'replied'})
const run=(name:string,call:ActivityCall,marks:ActivityRun['marks'],status:string):ActivityRun=>({run:'q-'+name,job:name,status,units:1,calls:[call],marks})

const fixture:Activity={as_of:at,since:at-3600,unreadable:0,truncated:false,hands_stopped:false,runs:[
  run('first',call('opus',at-3500,at-3300),[{kind:'passed',step:1,at:at-1600}], 'verified'),
  run('second',call('grok',at-1500,at-1200),[{kind:'failed',step:1,at:at-100},{kind:'failed',step:2,at:0}], 'failed'),
  run('still-running',call('devin',at-300,null),[], 'running'),
  run('unproved',call('qwen',at-600,at-400),[], 'verified'),
  run('out-of-window',call('opus',at-3700,at-3650),[{kind:'passed',step:1,at:at-3601}], 'verified'),
]}

for(const width of [320,390,585,950,1440])test(`Spool graph counts only dated recorded checks at ${width}px`,async({page})=>{
  await page.setViewportSize({width,height:820})
  await demo(page,{snapshot:calm.snapshot,activity:fixture},at)
  await visit(page,'Live')
  const graph=page.getByRole('region',{name:'Calls'}), rail=graph.getByRole('region',{name:'Recorded check results'})
  await expect(graph.getByRole('heading',{name:'Spool graph'})).toBeVisible()
  await expect(rail).toContainText('1 pass, 1 failure')
  await expect(rail).toContainText('1 check result without a usable time')
  await expect(rail).toContainText('not merged changes')
  const labels=await rail.getByRole('listitem').evaluateAll(rows=>rows.map(r=>r.getAttribute('aria-label')))
  expect(labels.length).toBeGreaterThanOrEqual(4)
  if(width<=585)expect(labels.length).toBeLessThanOrEqual(6)
  expect(labels.filter(l=>l?.includes('1 pass, 0 failures')).length).toBe(1)
  expect(labels.filter(l=>l?.includes('0 passes, 1 failure')).length).toBe(1)
  const bucket=(recorded:number)=>Math.floor((recorded-(at-3600))/(3600/labels.length))
  expect(labels[bucket(at-1600)]).toContain('1 pass, 0 failures')
  expect(labels[bucket(at-100)]).toContain('0 passes, 1 failure')
  expect(labels[bucket(at-3300)]).toContain('0 passes, 0 failures')
  // The completed call with a verified status but without a check event does not become a mark.
  await expect(graph.locator('.lanePlot .call.working')).toHaveCount(1)
  await expect(graph.locator('.lanePlot .call.replied')).toHaveCount(1)
  // The call that ended before the hour must not leave a ghost bar.
  await expect(graph.locator('.lanePlot .call.passed')).toHaveCount(1)
  await expect(graph.locator('.lanePlot').getByRole('button',{name:/, out-of-window,/})).toHaveCount(0)
  await expect(graph.locator('.lanePlot .call.failed')).toHaveCount(1)
  const geometry=await rail.getByRole('listitem').evaluateAll(rows=>rows.every(r=>{
    const b=r.getBoundingClientRect()
    return b.width>0&&r.scrollWidth<=r.clientWidth+1&&b.left>=0&&b.right<=innerWidth+1
  }))
  expect(geometry).toBe(true)
  // Existing graph navigation remains a single tab stop with arrow-key movement.
  const bar=graph.locator('.lanePlot .call[tabindex="0"]')
  await bar.focus()
  await expect(bar).toBeFocused()
  await page.keyboard.press('ArrowDown')
  await expect(graph.locator('.lanePlot .call:focus')).toHaveCount(1)
})

test('Spool graph does not turn an undated report into check time',async({page})=>{
  await demo(page,{snapshot:calm.snapshot,activity:{...fixture,as_of:0}},at)
  await visit(page,'Live')
  const rail=page.getByRole('region',{name:'Recorded check results'})
  await expect(rail).toContainText('Reading time unknown')
  await expect(rail).toContainText('0 passes, 0 failures')
  await expect(rail).toContainText('4 check results without a usable time')
  await expect(rail.getByRole('listitem')).toHaveCount(0)
})

test('Spool graph keeps a dated check even when no call was recorded',async({page})=>{
  const activity={...fixture,runs:[{...fixture.runs[0],calls:[],marks:[{kind:'passed' as const,step:1,at:at-10}]}]}
  await demo(page,{snapshot:calm.snapshot,activity},at)
  await visit(page,'Live')
  const graph=page.getByRole('region',{name:'Calls'})
  await expect(graph.getByText('No agent calls in the last hour')).toBeVisible()
  await expect(graph.getByRole('region',{name:'Recorded check results'})).toContainText('1 pass, 0 failures')
  await expect(graph.locator('.lanePlot .call')).toHaveCount(0)
})

test('A shorter or incomplete reading does not imply earlier zero checks',async({page})=>{
  await demo(page,{snapshot:calm.snapshot,activity:{...fixture,since:at-600,truncated:true,unreadable:1}},at)
  await visit(page,'Live')
  const rail=page.getByRole('region',{name:'Recorded check results'})
  await expect(rail).toContainText('0 passes, 1 failure')
  await expect(rail).toContainText('Reading starts at')
  const graph=page.getByRole('region',{name:'Calls'})
  await expect(graph).toContainText('Only the most recent runs are shown')
  await expect(graph).toContainText('1 run could not be read')
})

for(const width of [320,585,1200])test(`Live threads only recorded writer handoffs at ${width}px`,async({page})=>{
  await page.setViewportSize({width,height:820})
  const job=run('repair-table',{...call('agy',at-3300,at-3000),uses:'Gemini 4 Neon low',outcome:'quota'},[
    {kind:'handoff',step:1,at:at-2430,from:'agy',worker:'grok'},
    {kind:'failed',step:1,at:at-1800},{kind:'passed',step:2,at:at-840},
  ],'verified')
  // Going back to the original writer does not produce a transfer.
  job.calls.push({...call('grok',at-2400,at-2100),uses:'Grok 4.7 high'},
    {...call('agy',at-1200,at-900),step:2,uses:'Gemini 4 Neon high'})
  await demo(page,{snapshot:calm.snapshot,activity:{...fixture,runs:[job]}},at)
  await visit(page,'Live')
  const graph=page.getByRole('region',{name:'Calls'}),plot=graph.locator('.lanePlot'),thread=graph.locator('.lanePlot > svg > path')
  await expect(plot.locator('.call')).toHaveCount(3)
  await expect(thread).toHaveCount(1)
  await expect(graph.getByText('Writer handoff')).toBeVisible()
  await expect(graph.getByRole('region',{name:'Recorded check results'})).toContainText('1 pass, 1 failure')
  const source=plot.locator('.stopped'),target=plot.locator('.failed')
  await source.focus()
  await page.keyboard.press('ArrowDown')
  await expect(target).toBeFocused()
  await expect(page.getByRole('tooltip')).toContainText('Took over from Gemini 4 Neon low')
  await expect(plot.locator('[tabindex="0"]')).toHaveCount(1)
  await page.keyboard.press('ArrowUp')
  await expect(source).toBeFocused()
  await expect(page.getByRole('tooltip')).toContainText('Handed to Grok 4.7 high')
  await page.keyboard.press('Escape')
  expect(await thread.evaluate(p=>{
    const r=p.getBoundingClientRect(),box=p.closest('.lanePlot')!.getBoundingClientRect()
    return r.width>0&&r.height>0&&r.left>=box.left&&r.right<=box.right&&box.right<=innerWidth+1
  })).toBe(true)
  await graph.getByRole('button',{name:'15 min'}).click()
  await expect(thread).toHaveCount(0)
  await expect(graph.getByText('Writer handoff')).toHaveCount(0)
})

test('a handoff needs both writers from its own run and the matching attempt and time',async({page})=>{
  const a=call('agy',at-900,at-700),b=call('grok',at-600,at-300)
  const mark={kind:'handoff' as const,from:a.worker,worker:b.worker,step:1,at:at-650}
  const job=run('partial',a,[mark],'running')
  const runs=[job,{...job,run:'q-other',calls:[b]},
    ...[{...mark,step:2},{...mark,from:'other'},{...mark,at:b.start+1}].map((m,i)=>({
      ...job,run:'q-mismatch-'+i,calls:[a,b],marks:[m]}))]
  await demo(page,{snapshot:calm.snapshot,activity:{...fixture,runs}},at)
  await visit(page,'Live')
  await expect(page.locator('.lanePlot .call')).toHaveCount(8)
  await expect(page.locator('.lanePlot > svg > path')).toHaveCount(0)
  await expect(page.getByText('Writer handoff')).toHaveCount(0)
})

test('Live drops finished calls outside the current window while an older feed is displayed',async({page})=>{
  const edge=run('edge',call('agy',at-1300,at-900),[],'verified')
  const old=run('old',call('codex',at-1500,at-901),[],'verified')
  const older=run('older',call('codex',at-1700,at-1200),[],'verified')
  const spanning=run('spanning',call('agy',at-1100,at-700),[
    {kind:'handoff',step:1,at:at-690,from:'agy',worker:'grok'},
  ],'running')
  spanning.calls.push(call('grok',at-670,at-500))
  const current=run('current',call('opus',at-1400,null),[],'running')
  const activity={...fixture,runs:[edge,old,older,spanning,current]}
  await demo(page,{snapshot:calm.snapshot,activity},at)
  // Do not let the shorter feed arrive: this is the old reading during a range change.
  await page.evaluate(()=>{
    const shell=window as unknown as {__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:{op:string;minutes?:number}})=>Promise<unknown>};shortReads:number}
    const before=shell.__TAURI_INTERNALS__.invoke
    shell.shortReads=0
    shell.__TAURI_INTERNALS__.invoke=(command,frame)=>{
      if(frame.request.op==='activity'&&frame.request.minutes===15){shell.shortReads++;return new Promise(()=>{})}
      return before(command,frame)
    }
  })
  await visit(page,'Live')
  const graph=page.getByRole('region',{name:'Calls'}),plot=graph.locator('.lanePlot')
  const bar=(name:string)=>plot.getByRole('button',{name:new RegExp(', '+name+',')})
  await expect(plot.locator('.call')).toHaveCount(6)
  await graph.getByRole('button',{name:'15 min'}).click()
  await expect.poll(()=>page.evaluate(()=>(window as unknown as {shortReads:number}).shortReads)).toBe(1)
  await expect(bar('old')).toHaveCount(0)
  await expect(bar('older')).toHaveCount(0)
  await expect(graph.locator('.laneNames')).not.toContainText('Codex')
  // Equal is in the inclusive window; a call spanning the boundary or still
  // running remains visible. The handoff's endpoints really are in range.
  await expect(bar('edge')).toBeVisible()
  await expect(bar('spanning')).toHaveCount(2)
  await expect(bar('current')).toBeVisible()
  await expect(plot.locator('.call')).toHaveCount(4)
  await expect(plot.locator('svg > path.handoff')).toHaveCount(1)
  const span=plot.getByRole('button',{name:/^Gemini.*?, spanning,/}),working=bar('current'),box=(await plot.boundingBox())!
  expect((await span.boundingBox())!.width).toBeGreaterThan(6)
  expect(Math.abs((await working.boundingBox())!.x+ (await working.boundingBox())!.width-(box.x+box.width))).toBeLessThan(4)
  await bar('edge').focus()
  await page.keyboard.press('ArrowRight')
  await expect(span).toBeFocused()
  await expect(plot.locator('[tabindex="0"]')).toHaveCount(1)
  await page.clock.setFixedTime((at+1)*1000)
  await expect(bar('edge')).toHaveCount(0)
  await expect(plot.locator('.call')).toHaveCount(3)
  await expect(plot.locator('svg > path.handoff')).toHaveCount(1)
  await expect(plot.locator('[tabindex="0"]')).toHaveCount(1)
  await expect(span).toBeFocused()
})


test('a handoff at the current window edge needs both visible adjacent writers',async({page})=>{
  const crossing=run('crossing',call('codex',at-1800,at-905),[
    {kind:'handoff',step:1,at:at-890,from:'codex',worker:'grok'},
  ],'running')
  crossing.calls.push(call('grok',at-880,at-700))
  // Even if a reported timestamp is out of order, omission must not jump
  // across a different writer and fabricate a handoff from an earlier one.
  const gap=run('gap',call('agy',at-1000,at-750),[
    {kind:'handoff',step:1,at:at-690,from:'agy',worker:'grok'},
  ],'running')
  gap.calls.push(call('codex',at-1500,at-901),call('grok',at-680,at-400))
  await demo(page,{snapshot:calm.snapshot,activity:{...fixture,runs:[crossing,gap]}},at)
  await visit(page,'Live')
  const graph=page.getByRole('region',{name:'Calls'}),plot=graph.locator('.lanePlot')
  await expect(plot.locator('.call')).toHaveCount(5)
  await expect(plot.locator('svg > path.handoff')).toHaveCount(1)
  await graph.getByRole('button',{name:'15 min'}).click()
  await expect(plot.locator('.call')).toHaveCount(3)
  await expect(graph.locator('.laneNames')).not.toContainText('Codex')
  await expect(plot.locator('svg > path.handoff')).toHaveCount(0)
  await expect(graph.getByText('Writer handoff')).toHaveCount(0)
})
