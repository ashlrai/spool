// The tips of the window: one layer draws each of them, and the system none.
import type { Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { calm, demo } from './demo'

const tip=(page:Page)=>page.getByRole('tooltip')
/** Titles that the system would show for what is under the pointer. */
const native=(page:Page)=>page.evaluate(()=>{const on=[...document.querySelectorAll(':hover')].at(-1);return on?.closest('[title]')?.getAttribute('title')??''})

test('a title is told by the app, at once beside the last one, and stays the name of what it is on',async({page})=>{
  await demo(page)
  const [dark,phone]=['Phone','Customize'].map(name=>page.getByRole('button',{name,exact:true}).first())
  await dark.hover()
  await expect(tip(page)).toHaveCount(0)
  await expect(tip(page)).toBeVisible()
  expect(await native(page)).toBe('')
  // It goes over to the next one.
  await phone.hover()
  await expect(tip(page)).toContainText('Customize',{timeout:300})
  expect(await page.locator('.tip.glide').count()).toBe(1)
  await expect(page.getByRole('button',{name:'Customize',exact:true}).first()).toBeVisible()
  await page.mouse.move(720,500)
  await expect(tip(page)).toHaveCount(0)
  expect(await page.locator('[data-title]').count()).toBe(0)
})

test('a tip is inside the window, on a thread to what it explains, and the system shows none, on every page',async({page})=>{
  test.slow()
  await page.setViewportSize({width:900,height:700})
  await demo(page)
  for(const view of ['Home','Live','Work','Everything','Usage','Connections','Analytics','Shared memory']){
    await visit(page,view)
    await page.waitForTimeout(300)
    const spots=await page.evaluate(()=>[...document.querySelectorAll('[title]')].map(e=>e.getBoundingClientRect()).filter(r=>r.width&&r.top>0&&r.bottom<innerHeight&&r.left>0&&r.right<innerWidth).map(r=>[r.x+Math.min(r.width/2,60),r.y+r.height/2]))
    expect(spots.length,view).toBeGreaterThan(5)
    let told=0
    await page.mouse.move(...spots[0] as [number,number])
    await expect(tip(page).or(page.locator('main')).first()).toBeVisible()
    await page.waitForTimeout(450)
    for(const [x,y] of spots.filter((_,i)=>i%Math.ceil(spots.length/14)===0)){
      await page.mouse.move(x,y)
      await page.waitForTimeout(110)
      expect(await native(page),view).toBe('')
      const at=await page.evaluate(()=>{
        const tip=document.querySelector('.tip'),r=tip?.getBoundingClientRect();if(!r)return null
        return {out:Math.max(-r.left,-r.top,r.right-innerWidth,r.bottom-innerHeight),words:tip!.textContent}})
      if(!at)continue
      told++
      expect(at.words,view).toBeTruthy()
    }
    expect(told,view).toBeGreaterThan(0)
  }
})

/** A page of our own beside the app's layer, so each case stands alone. */
async function beside(page:Page,html:string){
  await demo(page)
  await page.evaluate(html=>{const d=document.createElement('div');d.id='own';d.style.cssText='position:fixed;inset:0;z-index:19;background:var(--paper);padding:60px;display:block';d.innerHTML=html;document.body.append(d)},html)
}

test('a button that is off says why, cut words are told whole, and what can be read is not told again',async({page})=>{
  await beside(page,`<button class="btn" disabled title="Finish the active queue first.">Save it</button><br><br>
    <p id="cut" style="width:90px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">A name that is far too long</p><br><br><b id="same" title="Ready">Ready</b>`)
  const off=(await page.getByRole('button',{name:'Save it'}).boundingBox())!
  await page.mouse.move(off.x+3,off.y+3)
  await expect(tip(page)).toHaveText('Finish the active queue first.')
  expect(await native(page)).toBe('')
  await page.locator('#cut').hover()
  await expect(tip(page)).toHaveText('A name that is far too long')
  await page.locator('#same').hover()
  await expect(tip(page)).toHaveCount(0)
})

test('the keyboard opens a tip and Escape closes it, a press closes it, and its words can be copied',async({page})=>{
  await beside(page,`<button class="btn" id="one">One</button> <button class="iconButton" id="two" title="Second thing" aria-keyshortcuts="Meta+B">2</button><button class="iconButton" id="three" title="Without a name"></button>`)
  await page.locator('#one').focus()
  await page.keyboard.press('Tab')
  // Safari goes to buttons only when the system says so.
  if(await page.evaluate(()=>document.activeElement?.id)!=='two')await page.keyboard.press('Alt+Tab')
  if(await page.evaluate(()=>document.activeElement?.id)==='two'){
    await expect(tip(page)).toContainText('Second thing')
    expect(await page.locator('#two').getAttribute('aria-describedby')).toBe(await tip(page).getAttribute('id'))
    await page.keyboard.press('Escape')
    await expect(tip(page)).toHaveCount(0)
  }
  await page.locator('#two').hover()
  await expect(tip(page).locator('kbd')).toHaveText(/B$/)
  // The pointer can go to the tip and take the words.
  const at=(await tip(page).boundingBox())!
  await page.mouse.move(at.x+14,at.y+16,{steps:6})
  await page.waitForTimeout(400)
  await page.mouse.dblclick(at.x+20,at.y+18)
  expect(await page.evaluate(()=>getSelection()!.toString().trim())).toBe('Second')
  // What has no other name keeps its name while its title is away.
  await page.locator('#three').hover()
  await expect(tip(page)).toHaveText('Without a name')
  await expect(page.getByRole('button',{name:'Without a name'})).toBeVisible()
  await page.mouse.down();await page.mouse.up()
  await expect(tip(page)).toHaveCount(0)
})

test('what comes to lie under a resting pointer says nothing until the hand moves',async({page})=>{
  await beside(page,`<button class="btn" id="before">Old</button>`)
  await page.locator('#before').evaluate(b=>b.addEventListener('click',()=>{b.outerHTML='<button class="btn" id="after" title="Another">New</button>'}))
  await page.locator('#before').click()
  await expect(page.locator('#after')).toBeVisible()
  await page.waitForTimeout(700)
  await expect(tip(page)).toHaveCount(0)
  const {x,y}=(await page.locator('#after').boundingBox())!
  await page.mouse.move(x+12,y+12)
  await expect(tip(page)).toHaveText('Another')
})

test('a button that a tip has to cover can still be pressed',async({page})=>{
  await beside(page,`<div style="display:grid;grid-template-columns:repeat(9,1fr);gap:2px">${'<button class="btn">x</button>'.repeat(40)}<button class="btn" id="on" title="It has buttons on all of its sides">y</button>${'<button class="btn">x</button>'.repeat(40)}</div>`)
  await page.locator('#on').hover()
  await expect(tip(page)).toBeVisible()
  const under=await page.evaluate(()=>{const r=document.querySelector('.tip')!.getBoundingClientRect();return document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)?.closest('button,#own')?.tagName})
  expect(under).toBeTruthy()
})

test('in a window of 200 pixels a tip stays inside',async({page})=>{
  await beside(page,`<button class="btn" id="edge" style="position:fixed;right:0;bottom:0" title="Three agents work now, and the oldest job is done in about four minutes.">Go</button>`)
  await page.setViewportSize({width:200,height:200})
  await page.locator('#edge').hover()
  await expect(tip(page)).toBeVisible()
  const r=(await page.locator('.tip').boundingBox())!
  expect(Math.min(r.x,r.y,200-r.x-r.width,200-r.y-r.height)).toBeGreaterThanOrEqual(7.5)
})

test('neighboring resource rows switch even as the pointer crosses their children',async({page})=>{
  await page.setViewportSize({width:1280,height:1000})
  await page.emulateMedia({reducedMotion:'reduce'})
  // The shared demo has a second OpenAI organization row with the same ID.
  // This fixture isolates exactly two adjacent subscription rows.
  await demo(page,{snapshot:{...calm.snapshot,accounts:calm.snapshot.accounts!.filter(a=>a.kind==='Subscription'&&['claude','openai'].includes(a.id))}})
  const subscriptions=page.locator('.pool section[aria-label="Subscriptions"]')
  const a=subscriptions.locator('[data-account="claude"]'),b=subscriptions.locator('[data-account="openai"]')
  const name=()=>tip(page).locator('.accountTip header b')
  await expect(a).toHaveCount(1)
  await expect(b).toHaveCount(1)
  await a.hover()
  await expect(name()).toHaveText('Claude subscription')
  // Two native pointerover-shaped events within the same row, before the short
  // switch delay has run, independent of the test runner's mouse event pacing.
  async function across(ids:string[],throughTip=false){
    await page.evaluate(({ids,throughTip})=>{
      for(const id of ids){
        const row=document.querySelector<HTMLElement>('.pool section[aria-label="Subscriptions"] [data-account="'+id+'"]')!,r=row.getBoundingClientRect()
        for(const [i,child] of [row,row.querySelector('b')!].entries())child.dispatchEvent(new PointerEvent('pointerover',{bubbles:true,pointerType:'mouse',clientX:r.left+4+i,clientY:r.top+5}))
      }
      if(throughTip)document.querySelector('.tipBody')!.dispatchEvent(new PointerEvent('pointerover',{bubbles:true,pointerType:'mouse'}))
    },{ids,throughTip})
  }
  await across(['openai'])
  await expect(name()).toHaveText('Codex subscription')
  await expect(a).not.toHaveAttribute('aria-describedby',await tip(page).getAttribute('id')??'')
  await expect(b).toHaveAttribute('aria-describedby',await tip(page).getAttribute('id')??'')
  // Reversing before the delay has run must keep the latest row, not a stale
  // queued target; a real mouse move afterwards should still work.
  await across(['claude','openai'])
  await page.waitForTimeout(150)
  await expect(name()).toHaveText('Codex subscription')
  // The old card is still copyable; returning to it cancels the pending switch
  // without stopping a fresh entry into the adjacent row afterwards.
  await across(['claude'],true)
  await page.waitForTimeout(150)
  await expect(name()).toHaveText('Codex subscription')
  await across(['claude'])
  await expect(name()).toHaveText('Claude subscription')
  // The blank target is part of this fixture, not an assumed empty Home coordinate.
  await page.evaluate(()=>{
    const blank=document.createElement('div')
    blank.id='tip-test-blank';blank.style.cssText='position:fixed;left:0;bottom:0;width:44px;height:44px;z-index:19'
    document.body.append(blank)
  })
  const blank=page.locator('#tip-test-blank')
  await blank.hover()
  await expect(tip(page)).toHaveCount(0)
  await blank.evaluate(e=>e.remove())
  await b.hover()
  await expect(name()).toHaveText('Codex subscription')
  await a.hover()
  await expect(name()).toHaveText('Claude subscription')
  await page.keyboard.press('Escape')
  await expect(tip(page)).toHaveCount(0)
})

test('rich sidebar tips stay beside the rail so the next resource remains reachable',async({page})=>{
  await page.setViewportSize({width:1440,height:930})
  await page.emulateMedia({reducedMotion:'reduce'})
  const accounts=[
    {id:'first',name:'First organization',kind:'Organization' as const,maker:'OpenAI',mark:'openai',state:'ready' as const,groups:[],workers:[],limits:[{id:'first-credit',name:'Credit',state:'current' as const,percent_left:75,dollars_left:150,dollars:200,tightest:true}],about:'It pays for calls with an API key and is not part of a subscription. A separate account can report its own usage. This synthetic explanation makes the card tall enough to miss a narrow adjacent row when only a few points are sampled.'},
    {id:'second',name:'Second organization',kind:'Organization' as const,maker:'Anthropic',mark:'anthropic',state:'ready' as const,groups:[],workers:[],limits:[{id:'second-credit',name:'Credit',state:'current' as const,percent_left:50,dollars_left:100,dollars:200,tightest:true}]},
  ]
  await demo(page,{snapshot:{...calm.snapshot,workers:{},groups:{},windows:{},accounts}})
  const rail=page.getByRole('navigation',{name:'Factory'})
  const a=rail.getByRole('button',{name:/^First organization/}),b=rail.getByRole('button',{name:/^Second organization/})
  await expect(a).toBeVisible()
  // The main view can have pressable controls beside the rail. The side scorer
  // should not instead hang a rich card over adjacent resource rows.
  await a.evaluate(row=>{
    // Isolate the geometry from unrelated Home content.
    document.querySelector('main')!.style.visibility='hidden'
    const r=row.getBoundingClientRect(),edge=row.closest('.rail')!.getBoundingClientRect().right
    for(const [id,x,y,width,height] of [
      ['side',edge+130,r.top-9,210,320],
      ['above',0,r.top-330,edge+120,318],
    ] as const){
      const button=document.createElement('button')
      button.className='btn';button.id='synthetic-'+id;button.textContent='Synthetic control'
      button.style.cssText='position:fixed;z-index:19;left:'+x+'px;top:'+y+'px;width:'+width+'px;height:'+height+'px'
      document.body.append(button)
    }
  })
  await a.hover()
  const title=tip(page).locator('.accountTip header b')
  await expect(title).toHaveText('First organization')
  const side=(await rail.boundingBox())!,card=(await page.locator('.tip').boundingBox())!
  expect(await b.evaluate(row=>{
    const r=row.getBoundingClientRect()
    return row.contains(document.elementFromPoint(r.left+r.width/2,r.top+r.height/2))
  })).toBe(true)
  expect(card.x).toBeGreaterThanOrEqual(side.x+side.width)
  // A control covered in the main view still receives pointer events.
  expect(await page.locator('#synthetic-side').evaluate(control=>{
    const r=control.getBoundingClientRect(),t=document.querySelector('.tip')!.getBoundingClientRect()
    const l=Math.max(r.left,t.left),right=Math.min(r.right,t.right),top=Math.max(r.top,t.top),bottom=Math.min(r.bottom,t.bottom)
    return right>l&&bottom>top&&control.contains(document.elementFromPoint((l+right)/2,(top+bottom)/2))
  })).toBe(true)
  await b.hover()
  await expect(title).toHaveText('Second organization')
  await page.keyboard.press('Escape')
  await expect(tip(page)).toHaveCount(0)
})
