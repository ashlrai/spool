import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { visit } from './app'
import { createFleet, test } from './native'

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
  await page.reload()
  await expect(button(page,'Expand sidebar')).toBeVisible()
  await page.keyboard.press('Control+b')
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
  await panel.getByRole('button',{name:'Hide Models',exact:true}).click()
  await expect(panel.getByRole('button',{name:'Hide Home',exact:true})).toBeDisabled()
  await expect.poll(()=>names(page)).toEqual(['Home','Live','Resources','Work'])
  await panel.getByRole('button',{name:'Move Recent work up',exact:true}).click()
  await panel.getByRole('button',{name:'Hide Fleet map',exact:true}).click()
  await expect.poll(()=>headings(page)).toEqual(['Recent work','Resource pool'])
  await panel.getByRole('button',{name:'Verdigris',exact:true}).click()
  await expect(page.locator('html')).toHaveAttribute('data-accent','verdigris')
  await panel.getByRole('button',{name:'Dim',exact:true}).click()
  await expect(page.locator('html')).toHaveAttribute('data-shade','dim')
  await panel.getByLabel('Quick prompt 1').fill('What is stuck?')
  await expect(page.locator('.suggestions')).toContainText('What is stuck?')
  await shot(page,'customize-dim')
  await page.reload()
  await expect.poll(()=>headings(page)).toEqual(['Recent work','Resource pool'])
  await expect(page.locator('html')).toHaveAttribute('data-shade','dim')
  await visit(page,'Everything')
  await expect(page.locator('.tabs button')).toHaveText(['Usage','Everything','Compute','Connections'])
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

test('spending mode switches in place and drops options that need all-in',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  const mode=page.getByRole('button',{name:/^Spending mode/})
  await expect(mode).toHaveAccessibleName('Spending mode: All-in')
  await mode.click()
  await shot(page,'mode')
  await native.idle()
  await page.getByRole('group',{name:'Spending mode'}).getByRole('button',{name:/Local only/}).click()
  await expect(mode).toHaveAccessibleName('Spending mode: Local only')
  await page.reload()
  await expect(mode).toHaveAccessibleName('Spending mode: Local only')
  await mode.click()
  await page.keyboard.press('Escape')
  await expect(page.getByRole('group',{name:'Spending mode'})).toHaveCount(0)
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
  await expect.poll(()=>headings(page)).toEqual(['Resource pool','Recent work'])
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

// WebKitGTK paints its own controls over ours. Chromium does not, so this
// checks that nothing is left for the system to paint.
test('lists and empty boxes look the same on every system',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await expect(page.locator('html')).toHaveCSS('font-family',/-webkit-system-font, system-ui/)
  await visit(page,'Connections')
  const machine=page.getByLabel('Machine',{exact:true})
  await button(page,'Run queue').click()
  const accept=page.getByRole('dialog',{name:'Run queue'}).getByLabel('Accept work')
  for(const list of [machine,accept]){
    await expect(list).toHaveCSS('appearance','none')
    await expect(list).toHaveCSS('background-image',/svg/)
    await expect(list).toHaveCSS('padding-right','26px')
  }
  await page.keyboard.press('Escape')
  await button(page,'Switch theme').click()
  for(const [name,box] of [
    ['Queue',page.getByLabel('Include previous revisions')],
    ['Shared memory',page.getByRole('radio',{name:/All connected workers/})],
  ] as const){
    await visit(page,name)
    await expect(box).toHaveCSS('appearance','none')
    expect(await box.boundingBox()).toMatchObject({width:14,height:14})
    await box.check()
    await expect(box).not.toHaveCSS('appearance','none')
  }
})
