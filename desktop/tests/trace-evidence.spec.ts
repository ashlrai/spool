import type { Page } from '@playwright/test'
import { expect, home, test, visit } from './app'
import { demo } from './demo'

test('an inferred tool end is not presented as recorded execution time',async({page})=>{
  const now=Math.floor(Date.now()/1000)
  const trace=[{event:'dispatch',at:now-5,seq:1,run:'q-fixture',detail:{step:1},calls:[
    {worker:'opus',role:'writer',step:1,start:now-5,end:now-4,elapsed_ms:1000,outcome:'stopped',notes:0,truncated:false,
      inferred_ends:[2],steps:[{n:1,kind:'reading',at:0,end:100,target:'example.txt'},
        {n:2,kind:'command',at:200,end:1000,target:'synthetic tool'}]}
  ]}]
  await demo(page,{trace},now)
  await expect(home(page)).toBeVisible()
  await page.evaluate(()=>window.dispatchEvent(new CustomEvent('spool-open',{detail:{sheet:{type:'trace',run:'q-fixture'}}})))
  const dialog=page.getByRole('dialog'),steps=dialog.getByRole('listbox',{name:'Steps'})
  const known=steps.getByRole('option',{name:/^Reading example.txt/}),inferred=steps.getByRole('option',{name:/^Running synthetic tool/})
  await expect(known).toHaveAccessibleName(/From 0 ms to 100 ms/)
  await expect(inferred).toHaveAccessibleName(/estimated.*end not reported/i)
  await expect(inferred.locator('time')).toHaveText('~800 ms')
  await expect(dialog.locator('.traceTotal')).toContainText('Worker calls are not model invocation counts')
  await expect(dialog.locator('.traceTotal').getByRole('img')).toHaveAttribute('aria-label',/Not recorded 900 ms/)
  await expect(dialog.locator('.traceTotal')).toContainText('1 call')
})

// Open the call from Live. A different writer can take over in the same attempt.
async function openRequest(page:Page,inputs:Record<string,unknown>[]){
  const now=Math.floor(Date.now()/1000),run='q-fixture'
  const trace=inputs.map((input,i)=>{
    const worker=i?'grok':'opus',at=now-60+i*10
    const call={worker,role:'writer',step:1,start:at,end:at+5,elapsed_ms:5000,outcome:i?'replied':'declined',
      notes:Array.isArray(input.notes)?input.notes.length:0,truncated:false,steps:[]}
    return {run,at,seq:i,event:'dispatch',detail:{step:1,role:'writer',workers:[worker],...input},calls:[call]}
  })
  const activity={as_of:now,since:now-3600,unreadable:0,truncated:false,
    runs:[{run,job:null,status:'finished',units:1,marks:[],calls:trace.flatMap(e=>e.calls)}]}
  await demo(page,{activity,trace},now)
  await visit(page,'Live')
  await page.locator('.lanePlot .call.replied').press('Enter')
  const calls=page.getByRole('dialog').locator('.traceCall')
  await expect(calls.last()).toHaveAttribute('open','')
  return calls
}

test('a request shows how many notes fit without guessing their share of its bytes',async({page})=>{
  await page.setViewportSize({width:585,height:740})
  const calls=await openRequest(page,[
    {input_bytes:1024,notes_omitted:[1,2],earlier_patch:true},
    {input_bytes:2048,notes:[3],notes_omitted:[1,2],earlier_patch:false},
  ])
  await expect(calls.last()).toContainText('2,048 bytes in this request')
  await expect(calls.last()).toContainText('1 of 3 notes included')
  await expect(calls.last()).toContainText('Earlier patch omitted')
  await expect(calls.last()).toContainText('no breakdown by source')
  await expect(calls.last()).not.toContainText('%')
  await calls.first().locator('summary').press('Enter')
  await expect(calls.first()).toContainText('1,024 bytes in this request')
  await expect(calls.first()).toContainText('0 of 2 notes included')
  await expect(calls.first()).toContainText('Earlier patch included')
  expect(await calls.evaluateAll(rows=>rows.every(row=>row.scrollWidth<=row.clientWidth+1))).toBe(true)
})

test('a missing size or conflicting note record stays unknown',async({page})=>{
  const calls=await openRequest(page,[{notes:[1]},{input_bytes:'private fixture',notes:[1],notes_omitted:[1]}])
  await expect(calls.last()).toContainText('Request size unknown')
  await expect(calls.last()).toContainText('Note coverage unknown')
  await expect(calls.last()).not.toContainText(/private fixture|of 2 notes/)
  await calls.first().locator('summary').press('Enter')
  await expect(calls.first()).toContainText('Request size unknown')
  await expect(calls.first()).toContainText('1 note included')
})
