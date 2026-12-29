import { expect, home, test } from './app'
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
