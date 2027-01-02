import { type Page } from '@playwright/test'
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, home } from './app'
import { createFleet, test } from './native'
import { characters, type Cell } from '../src/looks/characters'
import { picture, type PictureScene } from '../src/looks/picture'
import type { Scene } from '../src/looks/look'

/** The picture of a terminal as lines. A sign for each place, and no spaces at the end. */
const lines=(cells:ReturnType<typeof picture>,w:number)=>
  Array.from({length:cells.length/w},(_,row)=>cells.slice(row*w,row*w+w).map(cell=>cell.sign).join('').trimEnd()+'\n').join('')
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

function terminal():PictureScene{
  const account=(name:string,hue:PictureScene['accounts'][0]['hue'],left:number)=>({name,hue,left,says:left*100+'% left'})
  const job=(n:number,name:string,start:number,end:PictureScene['threads'][0]['end']=null)=>({account:n,name,start,end,rests:false,steps:[9998.5]})
  return {

  accounts:[account('Claude subscription','claude',0.75),account('Codex subscription','codex',0),account('Antigravity','google',1)],
  threads:[job(0,'fix-login',9200),job(2,'read-the-docs',9900),job(1,'dark-theme',7000,[8000,'passed']),
    job(0,'old-exports',7000,[9000,'failed']),job(1,'gave-up',7000,[9000,'left'])],
  span:3600,says:'2 agents at work',hint:'q leaves',dots:true}
}

test('the terminal picture is the same sign for sign',()=>{
  const ascii=terminal(),quiet=terminal()
  ascii.dots=false
  quiet.threads=quiet.threads.filter(thread=>thread.end)
  for(const [name,scene,wide,high] of [['work',terminal(),110,32],['letters',ascii,80,24],['quiet',quiet,60,20]] as const){
    const file=join(fileURLToPath(new URL('.',import.meta.url)),'..','..','tests','characters',name+'.txt')
    expect(lines(picture(scene,10000,wide,high),wide)).toBe(readFileSync(file,'utf8').replace(/\r\n/g,'\n'))
  }
})

/** The page alone, with a window that hears what it wishes. */
async function open(page:Page,scene:Scene,look?:string){
  await page.addInitScript(({scene,look})=>{
    const own=window as unknown as {wishes:string[];scene:unknown;__TAURI_INTERNALS__:unknown}
    own.wishes=[];own.scene=scene
    if(look)localStorage.setItem('spool.companion-look',look)
    own.__TAURI_INTERNALS__={invoke:async(command:string,{wish}:{wish:string})=>{
      if(command!=='companion')throw Error('Unknown invocation')
      own.wishes.push(wish)
      if(wish==='pointer')return (own as unknown as {pointer?:unknown}).pointer??{x:-1,y:-1,inside:false}
      return own.scene
    }}
  },{scene,look})
  await page.setViewportSize({width:240,height:240})
  await page.goto('/companion.html')
}
const wishes=(page:Page)=>page.evaluate(()=>(window as unknown as {wishes:string[]}).wishes.filter(w=>w!=='look'&&w!=='pointer'))
const drawn=(page:Page)=>page.locator('canvas').evaluate(c=>Number(c.dataset.drawn))
const signs=(page:Page)=>page.locator('canvas').evaluate(c=>Number(c.dataset.signs))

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

test('the resource pool expands in place and only Open Spool asks for the main window',async({page})=>{
  const asOf=1_800_000_000
  await page.clock.setFixedTime(asOf*1000)
  await open(page,{...work,status:{asOf,running:2,limits:4,lowest:3750,until:asOf+30}})
  const toggle=page.getByRole('button',{name:'Resource pool'}),details=page.getByRole('region',{name:'Resource pool'})
  await expect(toggle).toHaveAttribute('aria-expanded','false')
  await expect(details).toBeHidden()
  await toggle.click()
  await expect(toggle).toHaveAttribute('aria-expanded','true')
  await expect(details).toContainText('4 limits')
  await expect(details.getByRole('meter',{name:'Lowest limit left'})).toHaveAttribute('aria-valuenow','37.5')
  const show=details.getByRole('button',{name:'Open Spool'})
  await expect(show).toHaveAccessibleDescription(/Leader in Spool.*(Control|Command).*L/)
  await expect(page.locator('body')).not.toContainText(/fix-login|old-exports|codex/)
  for(const width of [480,240,140]){
    await page.setViewportSize({width,height:width})
    for(const part of [toggle,details,show,page.locator('.companionStatus')])await expect(part).toBeInViewport({ratio:1})
    expect((await toggle.boundingBox())!.y).toBeGreaterThanOrEqual(8) // Keep the resize edge free.
  }
  await show.focus()
  await page.keyboard.press('Escape')
  await expect(details).toBeHidden()
  await expect(toggle).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(show).toBeVisible()
  expect(await wishes(page)).toEqual([])
  await show.click()
  expect(await wishes(page)).toEqual(['open'])
})

test('private names cannot change the large companion picture',async({page})=>{
  const asOf=1_800_000_000
  await page.clock.install({time:new Date((asOf-60)*1000)})
  await page.clock.pauseAt(new Date(asOf*1000))
  await open(page,{...work,status:{asOf,running:2,limits:2,lowest:null,until:asOf+30}})
  await page.setViewportSize({width:480,height:480})
  await expect(page.locator('canvas')).toHaveAttribute('width',String(480*await page.evaluate(()=>devicePixelRatio)))
  await expect(page.locator('.companionStatus')).toContainText('Limits unknown')
  const before=await print(page)
  await page.evaluate(()=>{
    const own=window as unknown as {scene:Scene}
    own.scene.threads=own.scene.threads.map(t=>({...t,agent:'Private team',id:'secret',name:'Client project'}))
    own.scene.status!.limits=0
  })
  await page.clock.fastForward(2500)
  await expect(page.locator('.companionStatus')).toContainText('No limits listed')
  expect((await print(page))===before).toBe(true)
  await page.getByRole('button',{name:'Resource pool'}).click()
  await expect(page.getByRole('meter')).toHaveCount(0)
  await page.evaluate(()=>{(window as unknown as {scene:Scene}).scene.status=null})
  await page.clock.fastForward(2500)
  await expect(page.getByRole('region',{name:'Resource pool'})).toContainText('No reading')
  await expect(page.getByRole('img')).toHaveAccessibleName('Spool: Status unknown')
})

test('a reset expires the minimum locally, and a stuck reply cannot keep work alive',async({page})=>{
  const asOf=1_800_000_000
  await page.clock.install({time:new Date((asOf-60)*1000)})
  await page.clock.pauseAt(new Date(asOf*1000))
  await open(page,{...work,status:{asOf,running:2,limits:2,lowest:0,until:asOf+1}})
  const caption=page.locator('.companionStatus')
  await expect(caption).toContainText('Lowest 0% left')
  await page.getByRole('button',{name:'Resource pool'}).click()
  const details=page.getByRole('region',{name:'Resource pool'})
  await expect(details.getByRole('meter')).toHaveAttribute('aria-valuenow','0')
  await page.clock.fastForward(1000)
  await expect(caption).toContainText('Limits unknown')
  await expect(details).toContainText('Limit expired')
  await expect(details.getByRole('meter')).toHaveCount(0)
  expect(await page.evaluate(()=>(window as unknown as {wishes:string[]}).wishes.filter(w=>w!=='pointer'))).toEqual(['look'])
  await page.evaluate(()=>{
    const shell=window as unknown as {__TAURI_INTERNALS__:{invoke:()=>Promise<unknown>}}
    shell.__TAURI_INTERNALS__.invoke=()=>new Promise(()=>{})
  })
  await page.clock.fastForward(29000)
  await expect(caption).toHaveText('Status unknown')
  await expect(details).toContainText('Reading expired')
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
  await expect(page.getByRole('tooltip')).toContainText('1 passed, 1 failed')
  await expect(picture).not.toHaveAccessibleName(/old-exports|codex/)
  await page.mouse.click(120,120)
  expect(await wishes(page)).toEqual(['open'])
  await page.mouse.move(100,100);await page.mouse.down();await page.mouse.move(130,120,{steps:4});await page.mouse.up()
  expect(await wishes(page)).toEqual(['open','drag'])
})

test('a pull at the edge asks to change the size, and does not open Spool',async({page})=>{
  await open(page,work)
  await expect(page.getByRole('img')).toBeVisible()
  await page.mouse.move(2,120);await page.mouse.down()
  // So it also hears of a button that goes up outside of the window.
  expect(await page.getByRole('img').evaluate(canvas=>canvas.hasPointerCapture(1))).toBe(true)
  await page.mouse.move(0,120,{steps:3});await page.mouse.up()
  expect((await wishes(page)).filter(w=>w==='open'||w==='drag')).toEqual([])
  expect((await wishes(page)).some(w=>w==='resize')).toBe(true)
})

test('a long press opens Spool also when the page is not told about the pointer',async({page})=>{
  await open(page,work)
  await expect(page.getByRole('img')).toBeVisible()
  await page.mouse.move(120,120)
  await page.evaluate(()=>{(window as unknown as {pointer:{x:number;y:number;inside:boolean}}).pointer={x:120,y:120,inside:true}})
  await page.evaluate(()=>{
    const own=window as unknown as {made:number}
    own.made=0
    document.querySelector('canvas')!.addEventListener('pointermove',e=>{if(!e.isTrusted)own.made++})
  })
  await page.mouse.down()
  // The page makes up where the pointer is after 400 ms without a word from the system.
  await expect.poll(()=>page.evaluate(()=>(window as unknown as {made:number}).made)).toBeGreaterThan(1)
  await page.mouse.up()
  expect(await wishes(page)).toEqual(['open'])
})

test('pointing shows the words even when the page is not told about the pointer',async({page})=>{
  await open(page,work)
  await expect(page.getByRole('img')).toBeVisible()
  await page.evaluate(()=>{(window as unknown as {pointer:{x:number;y:number;inside:boolean}}).pointer={x:120,y:120,inside:true}})
  await expect(page.getByRole('tooltip')).toContainText('1 passed, 1 failed')
  await expect(page.getByRole('tooltip')).not.toContainText('old-exports')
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

test('at rest nothing is drawn, and a change redraws only the signs that changed',async({page})=>{
  await page.emulateMedia({reducedMotion:'reduce',colorScheme:'dark'})
  const rest:Scene={...work,threads:work.threads.filter(t=>t.passed!==null),waits:false,tip:'Spool: Ready'}
  await open(page,rest)
  await expect(page.getByRole('img')).toBeVisible()
  const first=await signs(page)
  expect(first).toBeGreaterThan(10)
  const drawnOnce=await drawn(page)
  await page.waitForTimeout(600)
  expect(await drawn(page)).toBe(drawnOnce)
  await page.evaluate(()=>{
    const own=window as unknown as {scene:Scene}
    own.scene={...own.scene,threads:own.scene.threads.map((thread,i)=>i?thread:{...thread,passed:!thread.passed})}
  })
  await expect.poll(()=>drawn(page),{timeout:10_000}).toBeGreaterThan(drawnOnce)
  const changed=await signs(page)
  expect(changed).toBeGreaterThan(0)
  expect(changed).toBeLessThan(first)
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
  const looks=page.getByRole('group',{name:'Companion look'})
  await expect(looks.getByRole('button',{name:'Characters'})).toHaveAttribute('aria-pressed','true')
  await looks.getByRole('button',{name:'Drawn'}).click()
  await expect(looks.getByRole('button',{name:'Drawn'})).toHaveAttribute('aria-pressed','true')
  expect(await page.evaluate(()=>localStorage.getItem('spool.companion-look'))).toBe('drawn')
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

const print=(page:Page)=>page.locator('canvas').evaluate((element:HTMLCanvasElement)=>element.toDataURL())
const ink=(page:Page)=>page.locator('canvas').evaluate((element:HTMLCanvasElement)=>{
  const {data}=element.getContext('2d')!.getImageData(0,0,element.width,element.height)
  let n=0
  for(let i=3;i<data.length;i+=4)if(data[i]>20)n++
  return n
})

test('each look keeps a fixed state, and only work moves',async({page})=>{
  await page.clock.setFixedTime(1_000_000)
  await page.emulateMedia({reducedMotion:'reduce',colorScheme:'dark'})
  for(const look of ['characters','drawn'] as const){
    await open(page,work,look)
    await expect(page.locator('canvas')).toHaveAttribute('data-look',look)
    const first=await print(page)
    expect(await ink(page)).toBeGreaterThan(80)
    await page.reload()
    await expect(page.locator('canvas')).toHaveAttribute('data-look',look)
    expect(await print(page)).toBe(first)
    await open(page,{...work,threads:work.threads.slice(2)},look)
    const rest=await print(page)
    await page.clock.setFixedTime(1_300_000)
    await page.reload()
    expect(await print(page)).toBe(rest)
    await page.clock.setFixedTime(1_000_000)
  }
})

test('the drawn look stays readable on light and dark, small and large',async({page})=>{
  await page.emulateMedia({reducedMotion:'reduce'})
  await open(page,work,'drawn')
  for(const scheme of ['light','dark'] as const){
    await page.emulateMedia({colorScheme:scheme,reducedMotion:'reduce'})
    for(const size of [140,240,480]){
      await page.setViewportSize({width:size,height:size})
      await expect.poll(()=>ink(page)).toBeGreaterThan(40)
      expect(await page.locator('canvas').evaluate((element:HTMLCanvasElement)=>{
        const {data}=element.getContext('2d')!.getImageData(0,0,element.width,Math.min(24,element.height))
        return data.some((_,i)=>i%4===3&&data[i]>20)
      })).toBe(true)
    }
  }
})

test('a large companion draws the terminal picture',async({page})=>{
  await page.emulateMedia({reducedMotion:'reduce',colorScheme:'dark'})
  await open(page,work,'characters')
  await page.setViewportSize({width:480,height:480})
  await expect(page.locator('canvas')).toHaveAttribute('data-look','characters')
  await expect.poll(()=>ink(page)).toBeGreaterThan(200)
  const large=await print(page)
  await page.setViewportSize({width:240,height:240})
  await expect.poll(()=>print(page)).not.toBe(large)
})
