// Opt-in, offline production-renderer captures. The only backend is the synthetic demo IPC.
// SPOOL_SITE_CAPTURE=1 SPOOL_TEST_CHROME=/path/to/chromium playwright test site-pictures --workers=1
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import type { Locator } from '@playwright/test'
import { test, expect, visit } from './app'
import { exampleFactory, invoice, openExample, loopFrame } from './site-factory'

test.skip(process.env.SPOOL_SITE_CAPTURE!=='1','Opt-in website captures')
test.use({deviceScaleFactor:2,timezoneId:'UTC',locale:'en-US',reducedMotion:'reduce',permissions:[],serviceWorkers:'block',offline:true})

// Read the shapes, actual seats, displayed product IDs and per-window values
// from Home. The site can animate these without shipping the desktop runtime.
async function loopData(loop:Locator){
  return loop.evaluate(root=>{
    const track=root.querySelector('.loopTrack')!,box=track.getBoundingClientRect()
    const mark=(el:Element)=>{
      const img=el.querySelector<HTMLImageElement>('img[data-brand]')!
      return {mark:img.dataset.brand!,mono:img.dataset.tone==='mono'}
    }
    const num=(v:number)=>+v.toFixed(2)
    const beads=Array.from(track.querySelectorAll<HTMLElement>('.bead'),el=>{
      const b=el.getBoundingClientRect()
      return {...mark(el),seat:Number(el.dataset.seat),x:num(190+(b.x+b.width/2-box.x)*198/box.width),y:num(50+(b.y+b.height/2-box.y)*104/box.height),
        count:Number(el.textContent),report:el.classList.contains('localActivity'),label:el.ariaLabel!.split('. Show')[0]}
    })
    const rings=Array.from(root.querySelectorAll('.standing .ring'),el=>({
      ...mark(el),label:el.getAttribute('aria-label')!,resting:el.classList.contains('resting'),
      left:Array.from(el.querySelectorAll('svg.ringThread g'),g=>{
        const value=g.querySelector('circle.left')?.getAttribute('stroke-dasharray')
        return value?parseFloat(value):g.querySelector('.unread')?null:0
      })
    }))
    return {front:track.querySelector('.loopFront')!.getAttribute('d'),back:track.querySelector('.loopBack')!.getAttribute('d'),beads,rings}
  })
}

for(const theme of ['light','dark'] as const)test('example factory in '+theme,async({page},info)=>{
  const out=info.outputPath('factory'),suffix=theme==='dark'?'-dark':''
  mkdirSync(out,{recursive:true})
  const data=exampleFactory()
  const {snapshot,activity}=data
  expect(new Set(snapshot.queue.jobs.map(j=>j.id)).size).toBe(snapshot.queue.jobs.length)
  expect(activity.runs.filter(r=>r.status==='running').map(r=>r.job)).toEqual(snapshot.queue.jobs.filter(j=>j.status==='running').map(j=>j.id))
  const errors=await openExample(page,theme,data)
  async function ready(){
    await page.mouse.move(1,1)
    await page.evaluate(async()=>{
      await document.fonts.ready
      await Promise.all(Array.from(document.images,img=>img.decode()))
      await new Promise(requestAnimationFrame)
    })
    await expect(page.locator('html')).toHaveAttribute('data-theme',theme)
    await expect(page.getByRole('tooltip')).toHaveCount(0)
  }
  async function shoot(name:string,part?:Locator,master=false){
    await ready()
    if(name.includes('changes')||name.includes('live')||name==='fleet'){
      const clipped=await page.locator(name.includes('changes')?'dialog .body, .diff, .modalTitle h2':name.includes('live')?'.laneLegend,.jobName>span,.laneNames .inlineName span':'.tpSpot b,.tpSpot small,.tpScroll').evaluateAll(nodes=>
        nodes.filter(n=>n.clientWidth&&(n.scrollWidth>n.clientWidth+1||n.scrollHeight>n.clientHeight+1)).map(n=>n.textContent?.substring(0,50)))
      expect(clipped,name+' has no clipped labels or scrollbars').toEqual([])
    }
    const visible=await page.locator('body').innerText()
    expect(visible).not.toMatch(/https?:\/\/|\S+@\S+\.\w+|\/(?:Users|home|work)\/|[a-f0-9]{40,}/i)
    const options={path:out+'/'+name+suffix+'.webp',type:'webp' as const,quality:master?86:90,
      scale:master?'device' as const:'css' as const,animations:'disabled' as const}
    if(part)await part.screenshot(options)
    else await page.screenshot(options)
  }
  const loop=page.locator('.hero .loop')
  await expect(loop.locator('.bead')).toHaveCount(9)
  await expect(loop.locator('.localActivity')).toHaveCount(3)
  await ready()
  const drawing=await loopData(loop)
  expect(drawing.beads.reduce((sum,b)=>sum+b.count,0)).toBe(data.snapshot.queue.counts.running)
  expect(drawing.beads.map(b=>b.mark)).toEqual(['codex','devin','claude-code','antigravity','qwen','grok','chatgpt-dot','claude-duet','instinct'])
  expect(drawing.rings.map(r=>r.left)).toEqual([[54,81],[0],[68],[31],[42,77],[92],[62],[null]])
  const version=JSON.parse(readFileSync('package.json','utf8')).version
  const seats=Number(readFileSync('src/Loop.tsx','utf8').match(/const SEATS=(\d+)/)?.[1])
  expect(seats).toBe(11)
  const capture={version,seats,...drawing}
  writeFileSync(out+'/factory-loop'+suffix+'.json',JSON.stringify(capture,null,2)+'\n')
  await page.screenshot({path:out+'/loop'+suffix+'.webp',type:'webp',quality:90,scale:'device',clip:await loopFrame(loop),animations:'disabled'})
  await shoot('home')
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true}).click()
  expect(activity.runs.flatMap(r=>r.calls)).toHaveLength(114)
  await expect(page.locator('.liveView .lead')).toHaveText('6 agents at work on 18 calls')
  await expect(page.locator('.lanePlot .call.working')).toHaveCount(18)
  await expect(page.locator('.laneLegend')).toBeInViewport({ratio:1})
  await expect(page.locator('.lanePlot .call.passed')).toHaveCount(snapshot.queue.counts.verified!)
  await expect(page.locator('.lanePlot .call.failed')).toHaveCount(snapshot.queue.counts.failed!)
  await shoot('live')
  await shoot('live@2x',undefined,true)
  await page.setViewportSize({width:436,height:1020})
  await ready()
  const legend=await page.locator('.laneLegend').boundingBox()
  await page.setViewportSize({width:436,height:Math.ceil(legend!.y+legend!.height)+16})
  await shoot('live-narrow',page.locator('main'),true)
  await page.setViewportSize({width:1440,height:900})
  await visit(page,'Changes')
  const changes=page.getByRole('table',{name:'Changes'})
  await changes.locator('button[title="'+invoice+'"]').click()
  const dialog=page.getByRole('dialog')
  await expect(dialog).toContainText('Reported model')
  await expect(dialog).toContainText('Round the invoice once')
  await expect(dialog).toContainText("Decimal('0.01')")
  await shoot('changes@2x',undefined,true)
  await shoot('changes')
  await shoot('patch',dialog,true)
  await page.setViewportSize({width:436,height:1020})
  await shoot('changes-narrow',dialog,true)
  await page.keyboard.press('Escape')
  await page.setViewportSize({width:1440,height:1280})
  await visit(page,'Everything')
  const map=page.locator('.tpMap')
  if(!await map.isVisible())await page.getByRole('button',{name:'Show the fleet map'}).click()
  await expect(map.locator('[data-os]')).toHaveCount(3)
  await expect(map.locator('[data-map-account]')).toHaveCount(3)
  const expand=page.getByRole('button',{name:'Show the whole map'})
  if(await expand.isVisible())await expand.click()
  await expect(map.locator('.tpScroll')).toHaveJSProperty('scrollTop',0)
  await expect(map.locator('[data-target]')).toHaveCount(2)
  await expect(map.locator('.tpSpot')).toHaveCount(27)
  await expect(map.locator('.tpModel')).toHaveCount(11)
  await expect(map.locator('[data-thread]')).toHaveCount(6)
  await expect(map).toContainText('A matched probe is not a session')
  await expect(map).toContainText('Owner-local activity report')
  await shoot('fleet@2x',map,true)
  await shoot('fleet',map)
  await shoot('everything')

  expect(errors).toEqual([])
})
