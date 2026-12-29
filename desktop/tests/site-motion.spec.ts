// Optional smooth time-lapse of the real Home component. Run the app's clock for
// one complete turn, holding the synthetic factory's observation time fixed.
import { mkdirSync, readFileSync } from 'node:fs'
import { test, expect } from './app'
import { exampleFactory, openExample, loopFrame } from './site-factory'

test.skip(process.env.SPOOL_SITE_MOTION!=='1','Opt-in website motion capture')
test.use({deviceScaleFactor:2,timezoneId:'UTC',locale:'en-US',reducedMotion:'reduce',permissions:[],serviceWorkers:'block',offline:true})

for(const theme of ['light','dark'] as const)test('Home turn in '+theme,async({page},info)=>{
  test.setTimeout(240_000)
  const dir=info.outputPath(theme)
  mkdirSync(dir,{recursive:true})
  const data=exampleFactory(),time=data.snapshot.as_of*1000
  const duration=Number(readFileSync('src/Loop.tsx','utf8').match(/const ROUND=([\d_]+)/)?.[1].replaceAll('_',''))
  expect(duration).toBe(270_000)
  const frames=18*24,step=duration/frames // 18 seconds at 24 fps, playing at 15x
  await page.clock.install({time:time-5000})
  await page.clock.pauseAt(time)
  const errors=await openExample(page,theme,data)
  const part=page.locator('.hero .loop')
  await expect(part.locator('.bead')).toHaveCount(9)
  await expect(part.locator('.standing .ring')).toHaveCount(8)
  await part.evaluate(async el=>{
    await document.fonts.ready
    await Promise.all(Array.from(document.images,img=>img.decode()))
    await new Promise<void>(resolve=>{
      const watch=new IntersectionObserver(([item])=>{if(item.isIntersecting){watch.disconnect();resolve()}})
      watch.observe(el)
    })
  })
  await page.clock.fastForward(1_000)
  await page.clock.setFixedTime(time)
  const clip=await loopFrame(part)
  const places=()=>part.locator('.bead').evaluateAll(el=>el.map(b=>getComputedStyle(b).translate))
  const start=await places()
  let previous:string[]=[]
  await page.emulateMedia({reducedMotion:'no-preference'})
  for(let i=0;i<frames;i++){
    await expect(part.locator('.bead.localActivity')).toHaveCount(3)
    const here=await places()
    expect(here).toHaveLength(9)
    expect(here).not.toEqual(previous)
    previous=here
    const path=dir+'/frame-'+String(i).padStart(3,'0')+'.png'
    await page.screenshot({path,clip,scale:'device',animations:'disabled'})
    await page.clock.fastForward(step)
    await page.clock.setFixedTime(time)
  }
  expect(await places()).toEqual(start)
  expect(errors).toEqual([])
})
