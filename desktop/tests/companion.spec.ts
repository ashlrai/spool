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
  rmSync(join(native.root,'hold'))
  await done
  expect(await read()).toMatchObject([{id:'fix-login',passed:true}])
})
