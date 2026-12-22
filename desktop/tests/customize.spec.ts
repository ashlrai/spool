import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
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

test('pages, Overview panels, prompts and color can be rearranged and reset',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  await expect(rail(page).locator('.navList .railLink')).toHaveCount(13)
  const before=await names(page)
  await button(page,'Customize').click()
  const panel=page.getByRole('complementary',{name:'Customize Spool'})
  await panel.getByRole('button',{name:'Move Usage up',exact:true}).click()
  await panel.getByRole('button',{name:'Hide Contribute',exact:true}).click()
  await expect(panel.getByRole('button',{name:'Hide Overview',exact:true})).toBeDisabled()
  await expect.poll(async()=>(await names(page)).slice(0,5)).toEqual(['Overview','Live','Work queue','Usage','Agents'])
  expect(await names(page)).not.toContain('Contribute')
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
  await page.keyboard.press('Control+k')
  await page.getByRole('searchbox').fill('Contribute')
  await page.keyboard.press('Enter')
  await expect(rail(page).getByRole('button',{name:'Contribute',exact:true})).toHaveAttribute('aria-current','page')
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
  await row('Changes').dragTo(row('Work queue'))
  await expect.poll(async()=>(await names(page)).slice(0,4)).toEqual(['Overview','Live','Changes','Work queue'])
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
  await expect(page.getByRole('dialog',{name:'Factory access'})).toBeVisible()
})

test('a damaged saved layout falls back without hiding a page',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({rail:9,leader:'x',accent:'<b>',prompts:[3,'ok'],
    nav:{order:['usage','usage','nope'],hidden:['overview','nope']},overview:{order:'no',hidden:['map']}})))
  await page.setViewportSize({width:1440,height:930})
  await native.load(page)
  await expect(rail(page).locator('.navList .railLink')).toHaveCount(13)
  const shown=await names(page)
  expect(new Set(shown).size).toBe(13)
  expect(shown).toContain('Overview')
  await expect(page.locator('html')).toHaveAttribute('data-accent','indigo')
  await expect.poll(()=>headings(page)).toEqual(['Resource pool','Recent work'])
})

test('fleet map links meet their cards at every width',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await expect(page.locator('.chart')).toBeVisible()
  for(const size of [1440,1024,790]){
    await page.setViewportSize({width:size,height:930})
    // The observer redraws after layout, so measure on a later frame.
    await page.evaluate(()=>new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done))))
    const gaps=await page.locator('.chart').evaluate(chart=>{
      const at=(el:Element)=>el.getBoundingClientRect(),box=at(chart)
      const paths=[...chart.querySelectorAll<SVGPathElement>('.wires path')].map(p=>{
        const a=p.getPointAtLength(0),b=p.getPointAtLength(p.getTotalLength())
        return {from:a.x+box.x,to:b.x+box.x,y:b.y+box.y}
      })
      const host=at(chart.querySelector('.hostNode')!)
      const workers=[...chart.querySelectorAll('.workerNode')].map(at)
      return {first:Math.abs(paths[0].to-host.left),painted:!!chart.querySelector('linearGradient[gradientUnits=userSpaceOnUse]'),
        rest:paths.slice(1).map((p,i)=>Math.max(Math.abs(p.from-host.right),Math.abs(p.to-workers[i].left),Math.abs(p.y-(workers[i].top+workers[i].height/2))))}
    })
    expect(gaps.painted).toBe(true)
    expect(gaps.first).toBeLessThan(2)
    expect(gaps.rest).toHaveLength(5)
    expect(Math.max(...gaps.rest)).toBeLessThan(2)
    await shot(page,'map-'+size)
  }
})
