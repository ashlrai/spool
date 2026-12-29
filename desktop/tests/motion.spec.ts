// How things answer a hand. All of it is in src/motion.css and src/motion.tsx.
import { readdirSync, readFileSync } from 'node:fs'
import type { Locator, Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { demo } from './demo'

// A round trip after the click can outlast the motion. Read the chosen button's
// effects after the app's selection observer has run, before the next paint.
async function expectMove(button:Locator,attribute:'aria-current'|'aria-pressed'){
  const moves=await button.evaluateHandle((el,attribute)=>{
    const seen:{of:string;time:number}[]=[]
    const observer=new MutationObserver(()=>{
      observer.disconnect()
      queueMicrotask(()=>{
        for(const animation of document.getAnimations()){
          const effect=animation.effect as KeyframeEffect
          if(effect.target===el)seen.push({of:effect.pseudoElement??'',time:Number(effect.getComputedTiming().duration)})
        }
      })
    })
    observer.observe(el,{attributeFilter:[attribute]})
    return seen
  },attribute)
  await button.click()
  await expect(button).toHaveAttribute(attribute,attribute==='aria-current'?'page':'true')
  expect(await moves.jsonValue()).toContainEqual({of:'::before',time:180})
  await moves.dispose()
}
const alive=(page:Page)=>page.emulateMedia({reducedMotion:'no-preference'})

test('there is one set of times, and only what runs on for a reason has its own',()=>{
  const styles=new URL('../src/',import.meta.url),own:string[]=[]
  for(const name of readdirSync(styles).filter(f=>f.endsWith('.css')&&f!=='fonts.css'))
    for(const [rule] of readFileSync(new URL(name,styles),'utf8').matchAll(/(?:transition|animation)(?:-duration)?:[^;}]*/g))
      if(/[\s:,](?:\d*\.)?\d+m?s\b/.test(rule))own.push(name+' '+rule)
  // A press goes in at once. A wheel turns, a light runs over an open call, and what grows with the clock grows evenly.
  expect(own).toEqual(['live.css transition:left 1s linear','live.css animation:callSweep 1.9s linear infinite',
    'motion.css transition-duration:var(--fast),var(--fast),var(--fast),var(--fast),40ms,40ms','spools.css animation:threadRun 4s linear infinite',
    'style.css animation:spin .88s linear infinite','trace.css transition:width 1s linear'])
  const [,...times]=/--fast:(.*?)s;--move:(.*?)s;--slow:(.*?)s;/.exec(readFileSync(new URL('style.css',styles),'utf8'))!
  for(const time of times.map(Number)){expect(time).toBeGreaterThanOrEqual(.08);expect(time).toBeLessThanOrEqual(.24)}
})

test('what is chosen goes from one to the next, in a row of choices as in the tabs',async({page})=>{
  await demo(page)
  await alive(page)
  await visit(page,'Usage')
  await page.waitForTimeout(500)
  await expectMove(page.locator('.tabs button').first(),'aria-current')
  await page.waitForTimeout(500)
  const kinds=page.locator('main .segmented button')
  await expectMove(kinds.nth(2),'aria-pressed')
  // The words of the others stay readable meanwhile: the plate is behind them.
  expect(await kinds.first().evaluate(b=>[getComputedStyle(b).isolation,getComputedStyle(b.parentElement!).isolation])).toEqual(['auto','isolate'])
})

test('a sheet has a moment to leave, and none with reduced motion',async({page})=>{
  await demo(page)
  const sheet=page.locator('dialog')
  const close=async()=>{
    await page.getByRole('button',{name:'Search and commands'}).click();await expect(sheet).toBeVisible()
    return page.evaluate(()=>new Promise<number>(done=>{
      const from=performance.now(),look=()=>document.querySelector('dialog')?requestAnimationFrame(look):done(performance.now()-from)
      document.querySelector('dialog')!.dispatchEvent(new Event('cancel',{cancelable:true}));look()}))
  }
  // A stalled frame can only make a leave look longer, so the fastest of three shows whether there was none.
  const quick=[await close(),await close(),await close()]
  expect(Math.min(...quick)).toBeLessThan(110)
  await alive(page)
  expect(await close()).toBeGreaterThanOrEqual(115)
  // Another one can come at once.
  await page.getByRole('button',{name:'Search and commands'}).click()
  await expect(sheet).toBeVisible()
  await expect(page.locator('.leaving')).toHaveCount(0)
})

test('the leader comes from where it stands',async({page})=>{
  await demo(page)
  await alive(page)
  await page.getByRole('button',{name:'Customize'}).first().click()
  const from=async(place:string)=>{
    await page.getByRole('group',{name:'Leader position'}).getByRole('button',{name:place}).click()
    return page.getByRole('complementary',{name:'Leader'}).evaluate(e=>getComputedStyle(e).animationName)
  }
  expect([await from('Left'),await from('Right'),await from('Bottom'),await from('Floating')]).toEqual(['asideInLeft','asideIn','asideUp','asideUp'])
})
