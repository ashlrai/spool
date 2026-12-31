import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Locator, type Page } from '@playwright/test'
import { soon, visit } from './app'
import { demo, keeps } from './demo'
import { answer, createFleet, test } from './native'
import type { Snapshot } from '../src/types'

const button=(page:Page,name:string)=>page.getByRole('button',{name,exact:true})
const rail=(page:Page)=>page.getByRole('navigation',{name:'Factory'})
const names=(page:Page)=>rail(page).locator('.navList .railLink').evaluateAll(all=>all.map(x=>x.getAttribute('aria-label')))
const headings=(page:Page)=>page.locator('main .view > *').evaluateAll(all=>all.map(x=>x.querySelector('h2')?.textContent).filter(Boolean))
async function shot(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(root){mkdirSync(root,{recursive:true});await page.screenshot({path:join(root,name+'.png'),animations:'disabled'})}
}

test('the sidebar collapses, stays collapsed and never traps a small window',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  await expect(rail(page)).toBeVisible()
  const width=async()=>(await rail(page).boundingBox())!.width
  expect(await width()).toBeGreaterThan(150)
  await button(page,'Collapse sidebar').click()
  expect(await width()).toBeLessThan(80)
  // An icon alone does not say what it is for. The accounts have a tooltip of their own.
  expect(await page.locator('.rail button:not(.account), .topbar .iconButton').evaluateAll(all=>all.filter(b=>!(b as HTMLElement).title&&!(b as HTMLElement).dataset.title).map(b=>b.ariaLabel))).toEqual([])
  // The name is hidden then, so the tip says it.
  await rail(page).getByRole('button',{name:'Resources',exact:true}).hover()
  await expect(page.getByRole('tooltip')).toHaveText('Resources')
  await page.reload()
  await expect(button(page,'Expand sidebar')).toBeVisible()
  await page.keyboard.press('ControlOrMeta+b')
  await expect(button(page,'Collapse sidebar')).toBeVisible()
  await page.setViewportSize({width:600,height:800})
  await expect.poll(width).toBeLessThan(60)
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)
})

test('places, tabs, Home panels, prompts and color can be rearranged and reset',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  const before=['Home','Live','Work','Resources','Insights']
  await expect.poll(()=>names(page)).toEqual(before)
  await button(page,'Customize').click()
  const panel=page.getByRole('complementary',{name:'Customize Spool'})
  await panel.getByRole('button',{name:'Move Resources up',exact:true}).click()
  await panel.getByRole('button',{name:'Hide Insights',exact:true}).click()
  await panel.getByRole('button',{name:'Move Usage up',exact:true}).click()
  await panel.getByRole('button',{name:'Hide Compute',exact:true}).click()
  await expect(panel.getByRole('button',{name:'Hide Home',exact:true})).toBeDisabled()
  await expect.poll(()=>names(page)).toEqual(['Home','Live','Resources','Work'])
  // What came out stands first, the map of all agents last.
  await expect.poll(()=>headings(page)).toEqual(['Recent work','Resource pool','Fleet map'])
  await panel.getByRole('button',{name:'Move Resource pool up',exact:true}).click()
  await panel.getByRole('button',{name:'Hide Fleet map',exact:true}).click()
  await expect.poll(()=>headings(page)).toEqual(['Resource pool','Recent work'])
  await panel.getByRole('button',{name:'Verdigris',exact:true}).click()
  await expect(page.locator('html')).toHaveAttribute('data-accent','verdigris')
  await panel.getByRole('button',{name:'Dim',exact:true}).click()
  await expect(page.locator('html')).toHaveAttribute('data-shade','dim')
  await panel.getByLabel('Quick prompt 1').fill('What is stuck?')
  await expect(page.locator('.suggestions')).toContainText('What is stuck?')
  await panel.getByRole('button',{name:'Add prompt',exact:true}).click()
  await expect(panel.getByLabel('Quick prompt 4')).toBeFocused()
  await panel.getByRole('button',{name:'Remove prompt 4',exact:true}).click()
  await shot(page,'customize-dim')
  await page.reload()
  await expect.poll(()=>headings(page)).toEqual(['Resource pool','Recent work'])
  await expect(page.locator('html')).toHaveAttribute('data-shade','dim')
  await visit(page,'Everything')
  await expect(page.locator('.tabs button')).toHaveText(['Usage','Everything','Connections'])
  await visit(page,'Analytics')
  await expect(rail(page).getByRole('button',{name:'Insights',exact:true})).toHaveAttribute('aria-current','page')
  await button(page,'Customize').click()
  await button(page,'Reset layout').click()
  await expect.poll(()=>names(page)).toEqual(before)
  await page.keyboard.press('Escape')
  await expect(panel).toHaveCount(0)
  await expect(button(page,'Customize')).toBeFocused()
})

test('dragging a row reorders it',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:1100})
  await native.load(page)
  await button(page,'Customize').click()
  const row=(name:string)=>page.locator('.arrange li',{hasText:name})
  await row('Insights').first().dragTo(row('Work').first())
  await expect.poll(()=>names(page)).toEqual(['Home','Live','Insights','Work','Resources'])
})

test('the leader resizes from either side and keeps its width',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  const leader=page.getByRole('complementary',{name:'Leader'})
  const handle=page.getByRole('separator',{name:'Resize leader'})
  const width=async()=>Math.round((await leader.boundingBox())!.width)
  const drag=async(by:number)=>{
    const b=(await handle.boundingBox())!
    await page.mouse.move(b.x+4,400);await page.mouse.down();await page.mouse.move(b.x+4+by,400,{steps:5});await page.mouse.up()
  }
  await expect(handle).toBeVisible()
  const start=await width()
  await drag(-120)
  expect(Math.abs(await width()-start-120)).toBeLessThan(3)
  await page.reload()
  await expect(handle).toBeVisible()
  expect(Math.abs(await width()-start-120)).toBeLessThan(3)
  await drag(-900)
  expect(await width()).toBeLessThanOrEqual(634)
  await button(page,'Customize').click()
  await page.getByRole('group',{name:'Leader position'}).getByRole('button',{name:'Left'}).click()
  await page.keyboard.press('Escape')
  const main=(await page.locator('main').boundingBox())!
  expect((await leader.boundingBox())!.x).toBeLessThan(main.x)
  const wide=await width()
  await handle.focus()
  await page.keyboard.press('ArrowLeft')
  expect(wide-await width()).toBeGreaterThan(10)
  await handle.dblclick()
  expect(await width()).toBe(start)
})

test('the leader goes where a person drags it, and stays there',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  const leader=page.getByRole('complementary',{name:'Leader'}),main=page.locator('main')
  const at=async()=>(await leader.boundingBox())!,page_=async()=>(await main.boundingBox())!
  const drag=async(x:number,y:number)=>{
    const b=(await leader.getByRole('heading',{name:'Leader'}).boundingBox())!
    await page.mouse.move(b.x+20,b.y+10);await page.mouse.down();await page.mouse.move(x+30,y-40,{steps:4});await page.mouse.move(x,y,{steps:4});await page.mouse.up()
  }
  await expect(leader).toBeVisible()
  await drag(20,500)
  expect((await at()).x).toBeLessThan((await page_()).x)
  await drag(700,920)
  expect((await at()).y).toBeGreaterThanOrEqual((await page_()).y+(await page_()).height-1)
  expect((await at()).width).toBeCloseTo((await page_()).width,0)
  // Over the page, where nothing gives way to it. What it is called stays under the pointer.
  await drag(600,300)
  const spot=await at(),wide=(await page_()).width
  expect(Math.abs(spot.y-290)).toBeLessThan(40)
  expect(wide).toBeGreaterThan(1100)
  await page.reload()
  await expect(leader).toBeVisible()
  expect(await at()).toEqual(spot)
  await page.getByRole('separator',{name:'Resize leader'}).focus()
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('ArrowRight')
  expect((await at()).height-spot.height).toBe(16)
  expect((await at()).width-spot.width).toBe(16)
  await page.setViewportSize({width:900,height:640})
  const small=await at()
  expect(small.x+small.width).toBeLessThanOrEqual(900)
  expect(small.y+small.height).toBeLessThanOrEqual(640)
  // The same without a mouse, and a press on the head alone moves nothing.
  await page.setViewportSize({width:1440,height:930})
  await leader.getByRole('heading',{name:'Leader'}).click()
  expect((await at()).x).toBe(spot.x)
  await leader.getByRole('button',{name:'Move leader'}).press('Enter')
  await leader.getByRole('group',{name:'Leader position'}).getByRole('button',{name:'Right'}).press('Enter')
  expect((await at()).x+(await at()).width).toBe(1440)
  await expect(leader.getByRole('group',{name:'Leader position'})).toHaveCount(0)
})

test('spending mode switches in place and drops options that need all-in',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  const mode=page.getByRole('button',{name:/^Spending mode/})
  await expect(mode).toHaveAccessibleName('Spending mode: All-in')
  await mode.click()
  await shot(page,'mode')
  await page.getByRole('group',{name:'Spending mode'}).getByRole('button',{name:/Local only/}).click()
  await expect(mode).toHaveAccessibleName('Spending mode: Local only')
  await page.reload()
  await expect(mode).toHaveAccessibleName('Spending mode: Local only')
  await mode.click()
  await page.keyboard.press('Escape')
  await expect(page.getByRole('group',{name:'Spending mode'})).toHaveCount(0)
})

test('how much of the plans Spool may use is one choice, and an account can have its own',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  const mode=page.getByRole('button',{name:/^Spending mode/}),menu=page.getByRole('group',{name:'Spending mode'}),chosen=()=>native.cli('pool')
  await mode.click()
  await menu.getByRole('button',{name:/^Up to a share/}).click()
  await expect(mode).toHaveAccessibleName('Spending mode: Up to 80%')
  await expect(menu).toContainText('The last 20% stays yours.')
  const share=menu.getByRole('textbox',{name:'Percent of every plan'})
  await share.fill('65')
  await share.press('Enter')
  await expect(mode).toHaveAccessibleName('Spending mode: Up to 65%')
  expect(chosen().may_use).toEqual({how:'share',percent:65})
  // Whoever goes on elsewhere means what they typed.
  await share.fill('70')
  await page.getByRole('main').click({position:{x:4,y:4}})
  await expect(menu).toHaveCount(0)
  await expect(mode).toHaveAccessibleName('Spending mode: Up to 70%')
  expect(chosen().may_use).toEqual({how:'share',percent:70})
  await mode.click()
  await share.fill('65')
  await share.press('Enter')
  await expect(mode).toHaveAccessibleName('Spending mode: Up to 65%')
  // Nothing and everything are not a share.
  await menu.getByRole('textbox').fill('0')
  await menu.getByRole('textbox').blur()
  await expect(menu.getByRole('textbox')).toHaveValue('65')
  await shot(page,'share')
  await page.keyboard.press('Escape')
  await visit(page,'Usage')
  const claude=page.getByRole('combobox',{name:'How much of Claude subscription Spool may use'})
  await expect(claude).toHaveValue('pool')
  await expect(claude.locator('option:checked')).toHaveText('Like the pool: up to 65%')
  await claude.selectOption('share')
  const own=page.getByRole('textbox',{name:'Percent of Claude subscription'})
  await expect(own).toHaveValue('80')
  await own.fill('50')
  await own.press('Enter')
  await expect.poll(()=>chosen().accounts.anthropic).toMatchObject({how:'share',percent:50,own:true})
  await page.getByRole('combobox',{name:/^How much of Codex/}).selectOption('leftover')
  await expect.poll(()=>chosen().accounts.openai).toMatchObject({how:'leftover',own:true})
  await expect(page.locator('.shares')).toContainText('Spool knows of nothing that would be lost.')
  await shot(page,'shares')
  await claude.selectOption('pool')
  await expect.poll(()=>chosen().accounts.anthropic).toMatchObject({percent:65,own:false})
  await mode.click()
  await expect(menu).toContainText('Some accounts have a choice of their own.')
  await menu.getByRole('button',{name:/^Only leftovers/}).click()
  await expect(mode).toHaveAccessibleName('Spending mode: Only leftovers')
  // What is local stays so, whatever was chosen for the plans.
  await mode.click()
  await menu.getByRole('button',{name:/^Local only/}).click()
  await expect(mode).toHaveAccessibleName('Spending mode: Local only')
  await expect(page.locator('.shares')).toHaveCount(0)
  expect(chosen().may_use).toEqual({how:'leftover'})
  // Where a share cannot be saved, the accounts stay out of it.
  await answer(page,'mayUse','No space left on device',true)
  await mode.click()
  await menu.getByRole('button',{name:/^Up to a share/}).click()
  await expect(page.getByRole('alert').filter({hasText:'No space left on device'})).toBeVisible()
  await expect(mode).toHaveAccessibleName('Spending mode: Local only')
  await expect(page.getByText('Factory settings saved on this device.')).toHaveCount(0)
})

test('a dialog opened with the mouse starts without a ring',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await page.getByRole('button',{name:'New job',exact:true}).first().click()
  const dialog=page.getByRole('dialog',{name:'New job'})
  await expect(dialog).toBeFocused()
  await expect(dialog).toHaveCSS('outline-style','none')
})

test('an untrusted pool offers review and cannot switch to all-in',async({page,native})=>{
  createFleet(native.root)
  await native.load(page)
  await page.getByRole('button',{name:/^Spending mode/}).click()
  const menu=page.getByRole('group',{name:'Spending mode'})
  await expect(menu.getByRole('button',{name:/All-in/})).toHaveCount(0)
  await menu.getByRole('button',{name:'Review access',exact:true}).click()
  await expect(page.getByRole('dialog',{name:'Factory settings'})).toBeVisible()
})

test('a damaged saved layout falls back without hiding a page',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({rail:9,leader:'x',accent:'<b>',prompts:[3,'ok'],
    nav:{order:['usage','usage','nope'],hidden:['overview','nope']},overview:{order:'no',hidden:['map']},resources:{order:[4],hidden:'x',grid:'yes'}})))
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  await expect.poll(async()=>[...await names(page)].sort()).toEqual(['Home','Insights','Live','Resources','Work'])
  await expect(page.locator('html')).toHaveAttribute('data-accent','indigo')
  await expect.poll(()=>headings(page)).toEqual(['Recent work','Resource pool'])
})

test('Home starts with results, and an order that somebody chose stays',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  // The older version saved its own order for everybody.
  await page.addInitScript(()=>{if(!localStorage.getItem('spool.layout'))localStorage.setItem('spool.layout',JSON.stringify(
    {accent:'walnut',overview:{order:['map','allowances','work'],hidden:[]}}))})
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  await expect.poll(()=>headings(page)).toEqual(['Recent work','Resource pool','Fleet map'])
  await expect(page.locator('html')).toHaveAttribute('data-accent','walnut')
  await button(page,'Customize').click()
  await button(page,'Move Fleet map up').click()
  await button(page,'Move Fleet map up').click()
  await button(page,'Move Recent work down').click()
  await expect.poll(()=>headings(page)).toEqual(['Fleet map','Resource pool','Recent work'])
  await page.reload()
  await expect.poll(()=>headings(page)).toEqual(['Fleet map','Resource pool','Recent work'])
})

test('Home counts what came out since the person left',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','job')
  const {token}=await native.trust()
  const s=await native.invoke<Snapshot>({token,request:{op:'snapshot',refresh:false}}), now=Date.now()/1000
  s.queue.jobs=([['verified',1],['failed',2],['verified',-1],['verified',-30]] as const).map(([status,hours],i)=>
    ({...s.queue.jobs[0],id:'job-'+i,status,updated_at:now+hours*3600}))
  await page.clock.install()
  await native.load(page)
  await answer(page,'snapshot',s)
  const summary=page.locator('.summary')
  await soon(page,expect=>expect(summary).toHaveText('In the last24 hoursVerified2Failed1'))
  await page.mouse.move(400,400)
  await page.mouse.move(410,400)
  await page.clock.fastForward('03:00:00')
  await expect(summary).toHaveText(/^Since you left3h.* agoVerified1Failed1$/)
  // Neither coming back nor opening the app again starts the count anew.
  await page.mouse.move(420,400)
  await page.reload()
  await answer(page,'snapshot',s)
  await soon(page,expect=>expect(summary).toHaveText(/^Since you left3h.* agoVerified1Failed1$/))
  await summary.getByRole('button',{name:'Failed'}).click()
  await expect(page.locator('table.jobs tbody tr')).toHaveCount(1)
})

test('the leader says who gets a message, and all that goes with it, before it is sent',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  const leader=page.getByRole('complementary',{name:'Leader'}), note=leader.locator('.disclosure summary'), rest=leader.getByText('No code, goals')
  await expect(note).toHaveText(/^Next eligible: .+\. Fallback: .+\. Data on your fleet and any notes you share with a team go along\. Details$/)
  await expect(rest).toBeHidden()
  await note.focus()
  await page.keyboard.press('Enter')
  await expect(rest).toBeVisible()
  await expect(leader.locator('.disclosure')).toContainText('project notes, pending leader handoffs and a network summary')
})

test('fleet map threads meet their cards at every width',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await expect(page.locator('.tpBox')).toBeVisible()
  for(const size of [2560,1440,1024,790,700]){
    await page.setViewportSize({width:size,height:930})
    // The observer redraws after layout, so measure on a later frame.
    await page.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done))))
    const map=await page.locator('.tpBox').evaluate(box=>{
      const at=(el:Element)=>{const r=el.getBoundingClientRect();return {left:r.left,right:r.right,y:r.top+r.height/2}}
      const origin=box.querySelector('svg')!.getBoundingClientRect(),spots=[...box.querySelectorAll('.tpSpot')].map(at)
      const near=(x:number,y:number,side:'left'|'right')=>Math.min(...spots.map(s=>Math.max(Math.abs(s[side]-x),Math.abs(s.y-y))))
      return {count:spots.length,gaps:[...box.querySelectorAll<SVGPathElement>('.tpWire')].map(p=>{
        const a=p.getPointAtLength(0),b=p.getPointAtLength(p.getTotalLength())
        return Math.max(a.x<60?0:near(a.x+origin.x,a.y+origin.y,'right'),near(b.x+origin.x,b.y+origin.y,'left'))})}
    })
    expect(map.count).toBe(6)
    expect(map.gaps).toHaveLength(6)
    expect(Math.max(...map.gaps)).toBeLessThan(2)
    await shot(page,'map-'+size)
  }
})

// WebKitGTK paints its own controls over ours. The engines here do not, so this
// checks that nothing is left for the system to paint.
test('lists and empty boxes look the same on every system',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','before-the-change')
  native.cli('queue','cancel','before-the-change')
  const file=join(native.root,'pool.json')
  writeFileSync(file,readFileSync(file,'utf8').replace('"limit":100,','"limit":99,'))
  await native.trust(true)
  await native.load(page)
  await expect(page.locator('html')).toHaveCSS('font-family',/-webkit-system-font, system-ui/)
  await visit(page,'Analytics')
  const days=page.locator('.analytics select')
  await button(page,'Run queue').click()
  const accept=page.getByRole('dialog',{name:'Run queue'}).getByLabel('Accept work')
  for(const list of [days,accept]){
    await expect(list).toHaveCSS('appearance','none')
    await expect(list).toHaveCSS('background-image',/svg/)
    await expect(list).toHaveCSS('padding-right','24px')
  }
  await page.keyboard.press('Escape')
  await button(page,'Switch theme').click()
  for(const [name,box] of [
    ['Queue',page.getByLabel('Earlier jobs')],
    ['Shared memory',page.getByRole('radio',{name:/All connected workers/})],
  ] as const){
    await visit(page,name)
    await expect(box).toHaveCSS('appearance','none')
    expect(await box.boundingBox()).toMatchObject({width:16,height:16})
    await box.check()
    await expect(box).not.toHaveCSS('appearance','none')
  }
  // Read from a picture. An engine may brighten the color it is given, and a
  // white tick would vanish on it.
  await visit(page,'Queue')
  const tick=page.getByLabel('Earlier jobs')
  await tick.check()
  await page.mouse.move(0,0)
  const [drawn,given]=await page.evaluate(async png=>{
    const image=new Image(),pen=document.createElement('canvas').getContext('2d')!
    image.src='data:image/png;base64,'+png
    await image.decode()
    pen.drawImage(image,0,0)
    return [[...pen.getImageData(7,2,1,1).data.slice(0,3)],getComputedStyle(document.body).accentColor.match(/\d+/g)!.map(Number)]
  },(await tick.screenshot()).toString('base64'))
  expect(Math.max(...drawn.map((c,i)=>Math.abs(c-given[i])))).toBeLessThan(20)
})

test('names, states and boxes line up with the words around them, whatever their icon',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','done-job')
  native.cli('queue','work')
  await native.trust(true)
  await native.load(page)
  // How far apart the middles, or the left edges, of these elements are.
  const apart=(these:Locator,left=false)=>these.evaluateAll((all,left)=>{
    const at=all.map(e=>e.getBoundingClientRect()).map(r=>left?r.left:(r.top+r.bottom)/2)
    return at.length>1?Math.max(...at)-Math.min(...at):NaN
  },left)
  await visit(page,'Routes')
  const names=page.getByRole('row',{name:/^team/}).locator('.inlineName')
  await expect(names).toHaveText(['Codex','Claude','Local model'])
  expect(await apart(names)).toBeLessThan(1)
  expect(await apart(page.locator('.workspace b,.railLink>span:not(.badge)'),true)).toBeLessThan(1)
  await visit(page,'Queue')
  expect(await apart(page.locator('.intro').locator('.lead,.btn'))).toBeLessThan(1)
  expect(await apart(page.getByRole('table',{name:'Done'}).locator('.rowButton,.status'))).toBeLessThan(.4)
  await button(page,'Settings').click()
  await expect(page.getByLabel('Trust this pool')).toBeVisible()
  for(const row of await page.locator('.checkRow').all())expect(await apart(row.locator('input,b'))).toBeLessThan(2)
  await page.keyboard.press('Escape')
  await button(page,'Search and commands').click()
  await expect(page.locator('.commands .spoolBrand').first()).toBeVisible()
  expect(await apart(page.locator('.commands button>span'),true)).toBeLessThan(1)
})

test('Safari 15.4 lays out its pages without the features it lacks',async({page,native})=>{
  // An engine drops what it does not know, so a wrong name stands for a new one.
  await page.route('**/*.css',route=>route.fulfill({contentType:'text/css',
    body:readFileSync('dist'+new URL(route.request().url()).pathname,'utf8')
      .replace(/container|cqi|subgrid|field-sizing|color-mix|\bsafe (?=center)/g,'x$&')}))
  const boxes=(css:string)=>page.locator(css).evaluateAll(all=>all.map(e=>e.getBoundingClientRect().toJSON()))
  // The narrowest window, six minutes past a line on Live, where the last time
  // stands closest to Now.
  await page.setViewportSize({width:790,height:900})
  await page.clock.setFixedTime((Math.ceil(Date.now()/6e5)*10+6)*6e4)
  await native.load(page)
  await expect(button(page,'Try offline')).toBeEnabled()
  const [{top,bottom}]=await boxes('.welcomeInner')
  expect(Math.min(top,900-bottom)).toBeGreaterThan(100)
  await button(page,'Try offline').click()
  await visit(page,'Live')
  await expect(page.locator('.lanePlot .call.passed')).toBeVisible()
  const lines=await boxes('.lanePlot .tick'),times=await boxes('.laneTimes time'),now=times.pop()!
  expect(times.length).toBeGreaterThan(2)
  for(const time of times){
    expect(Math.min(...lines.map(line=>Math.abs(line.x-time.x-time.width/2)))).toBeLessThan(2)
    expect(time.right).toBeLessThanOrEqual(now.left)
  }
  await visit(page,'Analytics')
  await expect(page.locator('.anResults section')).toHaveCount(2)
  expect(await page.locator('main').evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true)
})

test('where leftovers go is seen beside how much is used, and ends with one press',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  const kept=join(native.root,'.spool'),at=Math.floor(Date.now()/1000)-3600
  mkdirSync(kept,{recursive:true})
  writeFileSync(join(kept,'leftovers.json'),JSON.stringify({version:1,projects:['someone/app','ashlrai/spool'],label:'agent ready',accounts:['anthropic'],most:40,open:2,no_numbers:false,check:[],since:at}))
  const done=(issue:number,state:string,more={})=>({at,repo:'ashlrai/spool',issue,title:'Say what [is] missing',account:'anthropic',agent:'claude',model:'Opus 5.6',percent:1.5,state,...more})
  writeFileSync(join(kept,'contributions.json'),JSON.stringify([done(4,'landed',{url:'https://github.com/ashlrai/spool/pull/9',place:3}),done(5,'check_failed'),done(6,'open',{url:'https://github.com/ashlrai/spool/pull/10',waits:{on:'you',why:'owner asks a question.'}}),done(7,'open',{url:'https://github.com/ashlrai/spool/pull/11',waits:{on:'spool',why:'owner asks for a change.'}})]))
  await page.setViewportSize({width:1440,height:1400})
  await native.load(page)
  await visit(page,'Usage')
  const section=page.locator('section',{has:page.getByRole('heading',{name:'Where leftovers go'})})
  await expect(section).toContainText('goes to someone/app, then ashlrai/spool, at most 40% of each plan in a week.')
  await expect(section).toContainText('1 of 4 jobs landed, 2 still open')
  await expect(section).toContainText('6.0% of Claude subscription')
  await expect(section).toContainText('You are the 3rd person whose change landed there.')
  await expect(section.locator('.given li')).toHaveText([/^Open.*It waits for an agent\. owner asks for a change\./,/^Open.*It waits for you\. owner asks a question\./,/^Not sent/,/^Landed.*Say what is missing/])
  // Nothing keeps it going here, and that is said.
  await expect(section).toContainText('Nothing keeps it going at the moment.')
  await expect(section).toContainText('Stop it and start it again to allow that.')
  await shot(page,'leftovers')
  await section.getByRole('button',{name:'Stop'}).click()
  await expect(section.getByRole('button',{name:'Give them to a project'})).toBeVisible()
  expect(existsSync(join(kept,'leftovers.json'))).toBe(false)
  // What came of it stays.
  await expect(section).toContainText('1 of 4 jobs landed')
})

test('a person says once where leftovers go, how much and from which plans',async({page})=>{
  await demo(page,keeps)
  await page.evaluate(()=>{
    const shell=window as unknown as {sent:unknown[];__TAURI_INTERNALS__:{invoke:(name:string,frame:{request:{op:string}})=>unknown}},{invoke}=shell.__TAURI_INTERNALS__
    shell.sent=[]
    shell.__TAURI_INTERNALS__.invoke=(name,frame)=>{if(frame.request.op==='leftovers')shell.sent.push(frame.request);return invoke(name,frame)}
  })
  await visit(page,'Usage')
  await page.getByRole('button',{name:'Give them to a project'}).click()
  const form=page.getByRole('dialog',{name:'Give leftovers to a project'}),go=form.getByRole('button',{name:'Go on every week'}),projects=form.getByRole('textbox')
  await expect(form).toContainText('both in your name on GitHub')
  await expect(form).toContainText('at most three times for each request')
  await expect(projects).toHaveValue('ashlrai/spool')
  await projects.fill('--yes')
  await expect(form).toContainText('--yes is not a project.')
  await expect(go).toBeDisabled()
  await projects.fill('someone/app, ashlrai/spool')
  await form.getByRole('spinbutton',{name:/percent of a plan/}).fill('30')
  for(const name of await form.getByRole('checkbox').all())await name.uncheck()
  await expect(go).toBeDisabled()
  await form.getByRole('checkbox',{name:'Claude subscription'}).check()
  await go.click()
  await expect(form).toHaveCount(0)
  expect(await page.evaluate(()=>(window as unknown as {sent:unknown}).sent)).toEqual([{op:'leftovers',yes:{projects:['someone/app','ashlrai/spool'],most:30,open:3,accounts:['claude']}}])
})
