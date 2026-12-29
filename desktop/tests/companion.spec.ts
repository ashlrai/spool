import { type Page } from '@playwright/test'
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, home } from './app'
import { createFleet, test } from './native'
import { characters, type Cell } from '../src/looks/characters'
import type { Scene } from '../src/looks/look'

const text=(rows:(Cell|undefined)[][])=>rows.map(row=>row.map(c=>c?.sign??' ').join('').trimEnd()).join('\n')
const thread=(id:string,mark:string,at:number,passed:boolean|null=null)=>({id,name:id,agent:mark,mark,at,passed})
const work:Scene={tip:'Spool: 2 running. Needs you',waits:true,threads:[thread('fix-login','claude-code',900),thread('dark-theme','codex',950),
  thread('read-the-docs','antigravity',700,true),thread('old-exports','devin',800,false)]}

test('the picture is the same everywhere, and only work moves',()=>{
  const file=join('tests','companion.txt'),picture=text(characters(work,1000,36,20))
  if(process.env.SPOOL_PICTURES)writeFileSync(file,picture+'\n')
  expect(picture+'\n').toBe(readFileSync(file,'utf8'))
  expect(text(characters(work,1000.5,36,20))).not.toBe(picture)
  const quiet={...work,threads:work.threads.slice(2)}
  expect(text(characters(quiet,1000,36,20))).toBe(text(characters(quiet,1300,36,20)))
  // A knot for what passed, a frayed end for what failed, a sign for what waits.
  const has=(threads:Scene['threads'],sign:string)=>characters({...work,threads},1000,36,20).some(row=>row.slice(28).some(c=>c?.sign===sign))
  expect([has([work.threads[2]],'@'),has([work.threads[2]],'<'),has([work.threads[3]],'<')]).toEqual([true,false,true])
  expect(picture.startsWith(' (!)')).toBe(true)
  for(const [wide,high] of [[21,11],[36,20],[72,40]])expect(characters(work,1000,wide,high).length).toBe(high)
})

/** The page alone, with a window that hears what it wishes. */
async function open(page:Page,scene:Scene){
  await page.addInitScript(scene=>{
    const own=window as unknown as {wishes:string[];scene:unknown;__TAURI_INTERNALS__:unknown}
    own.wishes=[];own.scene=scene
    own.__TAURI_INTERNALS__={invoke:async(command:string,{wish}:{wish:string})=>{
      if(command!=='companion')throw Error('Unknown invocation')
      own.wishes.push(wish)
      return own.scene
    }}
  },scene)
  await page.setViewportSize({width:240,height:240})
  await page.goto('/companion.html')
}
const wishes=(page:Page)=>page.evaluate(()=>(window as unknown as {wishes:string[]}).wishes.filter(w=>w!=='look'))
const drawn=(page:Page)=>page.locator('canvas').evaluate(c=>Number(c.dataset.drawn))

test('the count and lowest limit fit even the smallest window without taking focus or presses',async({page})=>{
  const asOf=Math.floor(Date.now()/1000)
  await page.emulateMedia({reducedMotion:'reduce',colorScheme:'dark'})
  await page.addInitScript(()=>localStorage.setItem('spool.leader-profile',JSON.stringify({avatar:'compass',name:'Sample'})))
  await open(page,{...work,tip:'Spool: Paused. 318 running, 241 waiting. Needs you',
    status:{asOf,running:318,limits:2,lowest:9999,until:asOf+30}})
  const caption=page.locator('.companionStatus'),picture=page.getByRole('img',{name:/318 running.*Lowest 99.99% left/})
  await expect(picture).toBeVisible()
  await expect(picture).not.toHaveAccessibleName(/fix-login|old-exports|codex|Sample/)
  await expect(caption).toContainText('318 running')
  await expect(caption).toContainText('Lowest 99.99% left')
  for(const width of [480,240,140]){
    await page.setViewportSize({width,height:width})
    await expect(caption).toBeInViewport({ratio:1})
  }
  const before=await drawn(page)
  await picture.hover()
  const tip=page.getByRole('tooltip')
  await expect(tip).toBeInViewport({ratio:1})
  await expect(tip).toContainText('1 passed, 1 failed')
  await page.keyboard.press('Escape')
  await expect(tip).toHaveCount(0)
  for(const key of ['Tab','Enter','Space'])await page.keyboard.press(key)
  expect(await wishes(page)).toEqual([])
  expect(await drawn(page)).toBe(before)
  await page.mouse.click(70,120)
  await page.mouse.down();await page.mouse.move(90,120);await page.mouse.up()
  expect(await wishes(page)).toEqual(['open','drag'])
})

test('a reset expires the minimum locally, and a stuck reply cannot keep work alive',async({page})=>{
  const asOf=1_800_000_000
  await page.clock.install({time:new Date((asOf-60)*1000)})
  await page.clock.pauseAt(new Date(asOf*1000))
  await open(page,{...work,status:{asOf,running:2,limits:2,lowest:0,until:asOf+1}})
  const caption=page.locator('.companionStatus')
  await expect(caption).toContainText('Lowest 0% left')
  await page.clock.fastForward(1000)
  await expect(caption).toContainText('Limits unknown')
  expect(await page.evaluate(()=>(window as unknown as {wishes:string[]}).wishes)).toEqual(['look'])
  await page.evaluate(()=>{
    const shell=window as unknown as {__TAURI_INTERNALS__:{invoke:()=>Promise<unknown>}}
    shell.__TAURI_INTERNALS__.invoke=()=>new Promise(()=>{})
  })
  await page.clock.fastForward(29000)
  await expect(caption).toHaveText('Status unknown')
  await expect(page.getByRole('img')).toHaveAccessibleName('Spool: Status unknown')
})

test('the companion shares the trusted reading and asks no meter of its own',async({page,native})=>{
  createFleet(native.root)
  const scene=()=>native.invoke<Scene>({token:'',request:{op:'scene'} as never})
  const {token}=await native.trust()
  const {as_of}=await native.invoke<{as_of:number}>({token,request:{op:'snapshot',refresh:true}})
  const events=()=>readFileSync(join(native.root,'events'),'utf8')
  const before=events()
  expect((await scene()).status).toBeNull()
  await native.invoke({token:'',request:{op:'companion',on:true}})
  const report=await scene()
  expect(report.status).toEqual({asOf:as_of,running:0,limits:4,lowest:750,until:as_of+30})
  await open(page,report)
  await expect(page.locator('.companionStatus')).toContainText('Lowest 7.5% left')
  expect(events()).toBe(before)
  await native.invoke({token,request:{op:'settings',access:{trusted:false,allIn:false,autoRefresh:false}}})
  expect(await scene()).toMatchObject({status:null,threads:[]})
})

test('the signs leave the wallpaper visible and change contrast with appearance',async({page})=>{
  await page.emulateMedia({colorScheme:'light',reducedMotion:'reduce'})
  await open(page,{...work,threads:[]})
  const picture=page.getByRole('img',{name:work.tip})
  await expect(picture).toBeVisible()
  const ink=()=>picture.evaluate((element:HTMLCanvasElement)=>{
    const scale=window.devicePixelRatio
    // The first cell of (!), including the space around the glyph.
    const {data}=element.getContext('2d')!.getImageData(8*scale,0,7*scale,12*scale)
    const counts={clear:0,dark:0,light:0,solidDark:0,solidLight:0}
    for(let i=0;i<data.length;i+=4){
      const alpha=data[i+3],light=data[i]>150
      if(!alpha)counts.clear++
      if(alpha>100)counts[light?'light':'dark']++
      if(alpha===255)counts[light?'solidLight':'solidDark']++
    }
    return counts
  })
  await expect.poll(async()=>(await ink()).solidDark).toBeGreaterThan(0)
  const light=await ink()
  expect(light.clear).toBeGreaterThan(0)
  expect(light.light).toBeGreaterThan(0)
  const before=await drawn(page)
  await page.emulateMedia({colorScheme:'dark'})
  await expect.poll(async()=>(await ink()).solidLight).toBeGreaterThan(0)
  const dark=await ink()
  expect(dark.clear).toBe(light.clear)
  expect(dark.dark).toBeGreaterThan(0)
  expect(await drawn(page)).toBe(before+1)
})

test('it says in words what it shows, a click opens Spool and a drag moves it',async({page})=>{
  await open(page,work)
  const picture=page.getByRole('img',{name:/^Spool: 2 running\. Needs you/})
  await expect(picture).toBeVisible()
  await picture.hover()
  await expect(page.getByText('old-exports, failed')).toBeVisible()
  await page.mouse.click(120,120)
  expect(await wishes(page)).toEqual(['open'])
  await page.mouse.move(100,100);await page.mouse.down();await page.mouse.move(130,120,{steps:4});await page.mouse.up()
  expect(await wishes(page)).toEqual(['open','drag'])
})

test('it draws while agents work, and nothing while they rest or motion is reduced',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await open(page,work)
  await expect.poll(()=>drawn(page)).toBeGreaterThan(5)
  await page.emulateMedia({reducedMotion:'reduce'})
  await page.waitForTimeout(200)
  const before=await drawn(page)
  await page.waitForTimeout(600)
  expect(await drawn(page)).toBe(before)
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.evaluate(()=>{const own=window as unknown as {scene:{threads:{passed:unknown}[]}};own.scene={...own.scene,threads:own.scene.threads.filter(t=>t.passed!==null)}})
  await page.waitForTimeout(3000)
  const rests=await drawn(page)
  await page.waitForTimeout(600)
  expect(await drawn(page)).toBe(rests)
})

test('it is off until a person turns it on, and shows the jobs of the factory',async({page,native})=>{
  test.slow()
  createFleet(native.root)
  const scene=()=>native.invoke<Scene>({token:'',request:{op:'scene'} as never})
  const {token}=await native.trust(true)
  await native.load(page)
  await expect(home(page)).toBeVisible()
  await page.keyboard.press('ControlOrMeta+,')
  const item=page.getByRole('checkbox',{name:/^Show the companion on the desktop/})
  await expect(item).toBeEnabled()
  await expect(item).not.toBeChecked()
  await item.click()
  await expect(item).toBeChecked()
  expect(await native.invoke({token:'',request:{op:'companion'}})).toBe(true)

  writeFileSync(join(native.root,'hold'),'')
  native.cli('queue','add','mission.json','--id','fix-login')
  const done=native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await expect.poll(()=>existsSync(join(native.root,'holding')),{timeout:20_000}).toBe(true)
  const read=async()=>{await native.invoke({token,request:{op:'snapshot',refresh:false}});return (await scene()).threads.map(({id,agent,passed})=>({id,agent,passed}))}
  expect(await read()).toEqual([{id:'fix-login',agent:'Local model',passed:null}])
  expect((await scene()).status?.running).toBe(1)
  rmSync(join(native.root,'hold'))
  await done
  expect(await read()).toMatchObject([{id:'fix-login',passed:true}])
  expect((await scene()).status?.running).toBe(0)
})


test('a long truthful summary stays legible in the smallest companion',async({page})=>{
  const asOf=1_800_000_000
  await page.clock.setFixedTime(asOf*1000)
  await page.emulateMedia({reducedMotion:'reduce',colorScheme:'dark'})
  await open(page,{...work,tip:'Spool: Paused. 10000 running, 10000 waiting. Needs you',
    status:{asOf,running:10000,limits:2,lowest:9999,until:asOf+30}})
  await page.setViewportSize({width:140,height:140})
  const caption=page.locator('.companionStatus'),picture=page.getByRole('img')
  await expect(caption).toBeInViewport({ratio:1})
  await picture.hover()
  const tip=page.getByRole('tooltip')
  await expect(tip).toHaveText(/10000 running.*10000 waiting.*Needs you.*Lowest 99.99% left.*1 passed, 1 failed/)
  await expect(tip).toBeInViewport({ratio:1})
  for(const width of [240,480]){
    await page.setViewportSize({width,height:width})
    await expect(tip).toBeInViewport({ratio:1})
    const [t,c]=await Promise.all([tip.boundingBox(),caption.boundingBox()])
    expect(t!.y+t!.height).toBeLessThanOrEqual(c!.y)
  }
  await page.keyboard.press('Escape')
  await expect(tip).toHaveCount(0)
  expect(await wishes(page)).toEqual([])
})
