import type { Page } from '@playwright/test'
import { expect, test } from './app'
import { calm, demo } from './demo'

const small={width:585,height:430}
// A focused field can still be below the panel or behind its sticky title.
const covered=(el:Element)=>['#leader-message','#leader-model','.send','#leader-dictation'].filter(selector=>{
  const child=el.querySelector(selector)!,r=child.getBoundingClientRect(),pane=el.getBoundingClientRect()
  return r.top<pane.top||r.bottom>pane.bottom||!child.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))
})

for(const resize of [false,true])
test('the message stays in reach when '+(resize?'the bottom leader stacks':'moving the leader to the bottom'),async({page})=>{
  await page.setViewportSize(resize?{width:790,height:580}:small)
  await demo(page,{history:{turns:[],unreadable:0}})
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const panel=page.getByRole('complementary',{name:'Leader'})
  const message=panel.getByRole('textbox',{name:'Message the leader'})
  await button('Show leader').click()
  await expect(message).toBeFocused()
  await expect(panel.getByRole('region',{name:'Needs you'})).toBeVisible()
  await button('Move leader').click()
  await panel.getByRole('button',{name:'Bottom',exact:true}).press('Enter')
  if(resize){
    await page.keyboard.press('ControlOrMeta+l')
    await page.keyboard.insertText('Use blue')
    for(let i=0;i<4;i++)await page.keyboard.press('Shift+ArrowLeft')
    await page.setViewportSize(small)
  }
  await expect.poll(()=>panel.evaluate(covered)).toEqual([])
  await expect(message).toBeFocused()
  await page.keyboard.insertText('green')
  await expect(message).toHaveValue(resize?'Use green':'green')
  await expect(button('Send message')).toBeEnabled()
})

for(const compact of [true,false])
test('Escape returns from a position choice to Move leader in a '+(compact?'narrow':'wide')+' window',async({page})=>{
  if(compact)await page.setViewportSize(small)
  await demo(page,{history:{turns:[],unreadable:0}})
  if(compact)await page.getByRole('button',{name:'Show leader'}).press('Enter')
  const panel=page.getByRole('complementary',{name:'Leader'})
  const message=panel.getByRole('textbox',{name:'Message the leader'})
  const move=panel.getByRole('button',{name:'Move leader'})
  const choices=panel.getByRole('group',{name:'Leader position'})
  await message.fill('Use blue')
  await move.press('Enter')
  await expect(move).toHaveAttribute('aria-expanded','true')
  await choices.getByRole('button',{name:'Left'}).press('Escape')
  await expect(choices).toHaveCount(0)
  await expect(move).toHaveAttribute('aria-expanded','false')
  await expect(move).toBeFocused()
  // The next key reopens the choices, with the original position still selected.
  await page.keyboard.press('Enter')
  await expect(choices.getByRole('button',{name:'Right'})).toHaveAttribute('aria-pressed','true')
  await choices.getByRole('button',{name:'Floating'}).press('Enter')
  await expect(message).toBeFocused()
  await expect(message).toHaveValue('Use blue')
})

// The avatar, its open chat and the docked sidebar each keep their own geometry.
test('drag the open avatar chat by its title, edge and corner, then dock it',async({page})=>{
  await demo(page,{...calm,history:{turns:[],unreadable:0}})
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const panel=page.getByRole('complementary',{name:'Leader'}),orb=button('Open leader')
  const message=panel.getByRole('textbox',{name:'Message the leader'})
  const box=async()=>(await panel.boundingBox())!
  const drag=async(x:number,y:number,dx:number,dy:number)=>{
    await page.mouse.move(x,y);await page.mouse.down()
    await page.mouse.move(x+dx,y+dy,{steps:5});await page.mouse.up()
  }
  const sidebar=await box()
  await message.fill('Review this first')
  await button('Collapse leader to avatar').click()
  const node=await orb.boundingBox()
  await orb.press('Enter')
  await expect(message).toBeFocused()
  const start=await box()
  await drag(start.x+40,start.y+24,-240,-120)
  const moved=await box()
  expect(moved).toEqual({...start,x:start.x-240,y:start.y-120})
  await drag(moved.x+3,moved.y+120,-80,0)
  const wider=await box()
  expect(wider).toEqual({...moved,x:moved.x-80,width:moved.width+80})
  await drag(wider.x+wider.width-8,wider.y+wider.height-8,96,48)
  const sized=await box()
  expect(sized).toEqual({...wider,width:wider.width+96,height:wider.height+48})
  await expect(message).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(orb).toBeFocused()
  expect(await orb.boundingBox()).toEqual(node)
  await orb.press('Enter')
  expect(await box()).toEqual(sized)
  await expect(message).toHaveValue('Review this first')
  await button('Dock leader in sidebar').press('Enter')
  expect(await box()).toEqual(sidebar)
  await expect(message).toBeFocused()
  await expect(message).toHaveValue('Review this first')
})

test('the avatar chat resizes by keyboard and fits a smaller window',async({page})=>{
  await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({orb:true})))
  await demo(page,{history:{turns:[],unreadable:0}})
  const panel=page.getByRole('complementary',{name:'Leader'})
  const message=panel.getByRole('textbox',{name:'Message the leader'})
  await page.getByRole('button',{name:'Open leader'}).press('Enter')
  await message.fill('Still here')
  const box=async()=>(await panel.boundingBox())!
  const screen=page.viewportSize()!
  const start=await box(),grip=panel.getByRole('separator',{name:'Resize leader'})
  await expect(grip).toBeVisible()
  await grip.press('ArrowLeft')
  await grip.press('ArrowUp')
  await grip.press('Shift+ArrowRight')
  const sized=await box()
  expect(sized).toEqual({...start,x:start.x+16,width:start.width-16,height:start.height-16})
  await expect(grip).toHaveAttribute('aria-valuetext',sized.width+' px wide, '+sized.height+' px high')
  await page.setViewportSize({width:320,height:390})
  const smallBox=await box()
  expect(smallBox.x+smallBox.width).toBeLessThanOrEqual(312)
  expect(smallBox.y+smallBox.height).toBeLessThanOrEqual(382)
  await expect(grip).toBeFocused()
  await expect.poll(()=>panel.evaluate(covered)).toEqual([])
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  await expect(message).toHaveValue('Still here')
  await page.setViewportSize(screen)
  expect(await box()).toEqual(sized)
  await grip.press('Home')
  expect(await box()).toEqual(start)
})

// Who presses a grip wants it to hear the next key. Focusing it from a test would hide that it does not.
async function opened(page:Page,layout:object,size?:{width:number;height:number}){
  if(size)await page.setViewportSize(size)
  await page.addInitScript(layout=>{if(!localStorage.getItem('spool.layout'))localStorage.setItem('spool.layout',JSON.stringify(layout))},layout)
  await demo(page,{...calm,history:{turns:[],unreadable:0}})
  await expect(page.locator('.shell')).toBeVisible()
  await page.keyboard.press('ControlOrMeta+l')
  const panel=page.getByRole('complementary',{name:'Leader',exact:true})
  const message=panel.getByRole('textbox',{name:'Message the leader'})
  await expect(message).toBeFocused()
  return {panel,message,grip:panel.getByRole('separator',{name:'Resize leader'}),box:async()=>(await panel.boundingBox())!,
    caret:()=>message.evaluate((e:HTMLTextAreaElement)=>e.selectionStart)}
}
// WebKit can take Control+Left as browser history Back. Observe the real key
// after the app's handlers, then stop only that browser default in this fixture.
async function modifierArrow(page:Page,other:string,key:string){
  await page.evaluate(({other,key})=>{
    const w=window as unknown as {modifierReceipt:{seen:boolean[];stop:()=>void}}
    const seen:boolean[]=[]
    const matches=(event:KeyboardEvent)=>event.key===key&&event.ctrlKey===(other==='Control')&&
      event.altKey===(other==='Alt')&&event.metaKey===(other==='Meta')&&!event.shiftKey
    const listener=(event:KeyboardEvent)=>{
      if(!matches(event))return
      seen.push(event.defaultPrevented)
      event.preventDefault()
    }
    // Arm at document bubble so even app window handlers reinstalled by a
    // render before this key are already registered ahead of the observer.
    const arm=(event:KeyboardEvent)=>{if(matches(event))window.addEventListener('keydown',listener)}
    document.addEventListener('keydown',arm)
    w.modifierReceipt={seen,stop:()=>{
      document.removeEventListener('keydown',arm)
      window.removeEventListener('keydown',listener)
    }}
  },{other,key})
  await page.keyboard.press(other+'+'+key)
  const seen=await page.evaluate(()=>{
    const {modifierReceipt}=window as unknown as {modifierReceipt:{seen:boolean[];stop:()=>void}}
    modifierReceipt.stop()
    return modifierReceipt.seen
  })
  // A stopped event is missing; one the app consumed was already prevented.
  expect(seen).toEqual([false])
}
const phones=[{width:320,height:700},{width:390,height:700}]
for(const [name,layout,key,by,moves,sizes] of [
  ['at the right',{side:'right'},'ArrowRight',{width:-16},false,[undefined]],
  ['at the left',{side:'left'},'ArrowLeft',{width:-16},false,[undefined]],
  ['at the bottom',{side:'bottom'},'ArrowUp',{height:16},false,[undefined,...phones]],
  ['floating',{side:'float'},'ArrowUp',{height:-16},true,[undefined,...phones]],
  ['opened from its avatar',{orb:true},'ArrowLeft',{width:-16},true,[undefined,...phones]],
] as const)for(const size of sizes)
test('a pressed grip hears the arrow keys with the leader '+name+(size?', '+size.width+' px wide':''),async({page})=>{
  const {message,grip,box,caret}=await opened(page,layout,size)
  await page.keyboard.insertText('abc')
  const start=await box()
  // In the message they move the caret and nothing else.
  await page.keyboard.press('ArrowLeft')
  expect(await caret()).toBe(2)
  expect(await box()).toEqual(start)
  await grip.click()
  await expect(grip).toBeFocused()
  await page.keyboard.press(key)
  const sized=await box()
  expect(sized).toMatchObject({width:start.width+('width' in by?by.width:0),height:start.height+('height' in by?by.height:0)})
  if(moves){
    await page.keyboard.press('Shift+ArrowUp')
    expect(await box()).toEqual({...sized,y:sized.y-16})
    await page.keyboard.press('Shift+ArrowDown')
  }
  // With these the arrows belong to the system or the browser.
  for(const other of ['Control','Alt','Meta'])await modifierArrow(page,other,key)
  expect(await box()).toEqual(sized)
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  await expect(message).toHaveValue('abc')
  expect(await caret()).toBe(2)
})

test('a dragged grip keeps the arrow keys, unless somebody writes',async({page})=>{
  const {message,grip,box}=await opened(page,{side:'right'})
  const drag=async(by:number)=>{
    const at=(await grip.boundingBox())!
    await page.mouse.move(at.x+4,400);await page.mouse.down();await page.mouse.move(at.x+4+by,400,{steps:4});await page.mouse.up()
  }
  // An input method ends what it composes once the field loses the focus.
  await message.evaluate(e=>e.addEventListener('blur',()=>{document.title='left'}))
  await drag(-60)
  await expect(message).toBeFocused()
  await expect(page).not.toHaveTitle('left')
  // A hand that shakes while it clicks drags nothing.
  await drag(-2)
  await expect(grip).toBeFocused()
  await page.getByRole('button',{name:'Move leader'}).focus()
  await drag(-60)
  const wide=(await box()).width
  await page.keyboard.press('ArrowRight')
  expect((await box()).width).toBe(wide-16)
})

test('the arrow keys go to the list of who answers and to the search while these are open',async({page})=>{
  const {panel,grip,box}=await opened(page,{orb:true})
  await grip.click()
  await page.keyboard.press('ArrowLeft')
  const sized=await box()
  for(const [open,field] of [['j',page.getByRole('dialog',{name:'Who answers'}).getByRole('combobox')],['k',page.getByLabel('Search views, agents and jobs')]] as const){
    await page.keyboard.press('ControlOrMeta+'+open)
    await expect(field).toBeFocused()
    await page.keyboard.press('ArrowDown')
    await page.keyboard.press('Shift+ArrowLeft')
    await page.keyboard.press('Escape')
    await expect(field).toHaveCount(0)
    await expect(panel).toBeVisible()
    expect(await box()).toEqual(sized)
  }
})

test('the avatar hears the arrow keys after a drag, but not those of the system',async({page})=>{
  const {panel}=await opened(page,{orb:true})
  await page.keyboard.press('Escape')
  await expect(panel).toBeHidden()
  const orb=page.getByRole('button',{name:'Open leader',exact:true}),box=async()=>(await orb.boundingBox())!,from=await box()
  await page.getByRole('button',{name:'Search and commands'}).focus()
  await page.mouse.move(from.x+24,from.y+24);await page.mouse.down();await page.mouse.move(from.x-176,from.y-176,{steps:4});await page.mouse.up()
  await expect(panel).toBeHidden()
  const dragged=await box()
  await page.keyboard.press('ArrowLeft')
  expect(await box()).toEqual({...dragged,x:dragged.x-16})
  for(const other of ['Control','Alt','Meta'])await modifierArrow(page,other,'ArrowLeft')
  expect(await box()).toEqual({...dragged,x:dragged.x-16})
})

for(const [name,small,key,wanted] of [
  ['width',{width:585,height:700},'ArrowUp',[400,584]],
  ['height',{width:1000,height:480},'ArrowLeft',[384,600]],
] as const)test('floating Leader keeps its saved '+name+' during one-axis keyboard resizing',async({page})=>{
  await page.route(/^https?:\/\//,route=>new URL(route.request().url()).origin==='http://127.0.0.1:1421'?route.fallback():route.abort())
  const {grip:handle,message}=await opened(page,{version:2,side:'float',orb:false,leader:400,tall:600,spot:[10,10]},small)
  const saved=()=>page.evaluate(()=>{const {leader,tall}=JSON.parse(localStorage.getItem('spool.layout')!);return [leader,tall]})
  await expect(handle).toBeVisible()
  await page.evaluate(()=>{
    const api=(window as unknown as {__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:{op:string;id:string;message:string}})=>Promise<unknown>},sent:string[]})
    const invoke=api.__TAURI_INTERNALS__.invoke
    api.sent=[]
    api.__TAURI_INTERNALS__.invoke=(command,frame)=>{
      if(frame.request.op!=='lead')return invoke(command,frame)
      api.sent.push(frame.request.message)
      return Promise.resolve({id:frame.request.id,message:frame.request.message,status:'verified'})
    }
  })
  const sent=()=>page.evaluate(()=>(window as unknown as {sent:string[]}).sent)
  await message.fill('Keep this draft')
  await message.evaluate((el:HTMLTextAreaElement)=>el.setSelectionRange(10,15))
  await handle.focus()
  await handle.press(key)
  await expect.poll(saved).toEqual(wanted)
  await page.setViewportSize({width:1440,height:930})
  await expect.poll(async()=>{
    const b=(await page.getByRole('complementary',{name:'Leader'}).boundingBox())!
    return [Math.round(b.width),Math.round(b.height)]
  }).toEqual(wanted)
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  await expect(message).toHaveValue('Keep this draft')
  expect(await message.evaluate((el:HTMLTextAreaElement)=>[el.selectionStart,el.selectionEnd])).toEqual([10,15])
  expect(await sent()).toEqual([])
  await page.getByRole('button',{name:'Send message'}).click()
  await expect.poll(sent).toEqual(['Keep this draft'])
})

test('floating Leader pointer resize restores the untouched default axis at zero delta',async({page})=>{
  await page.route(/^https?:\/\//,route=>new URL(route.request().url()).origin==='http://127.0.0.1:1421'?route.fallback():route.abort())
  const {grip:handle}=await opened(page,{version:2,side:'float',orb:false,leader:null,tall:600,spot:[10,10]},{width:1000,height:700})
  const shell=page.locator('.shell')
  await expect(handle).toBeVisible()
  const b=(await handle.boundingBox())!, x=b.x+b.width/2,y=b.y+b.height/2
  await page.mouse.move(x,y);await page.mouse.down()
  await page.mouse.move(x+24,y-16)
  await expect.poll(()=>shell.evaluate(el=>el.style.getPropertyValue('--leader'))).not.toBe('')
  await page.mouse.move(x,y-16)
  await page.mouse.up()
  await expect.poll(()=>page.evaluate(()=>{const {leader,tall}=JSON.parse(localStorage.getItem('spool.layout')!);return [leader,tall]})).toEqual([null,584])
  await expect.poll(()=>shell.evaluate(el=>el.style.getPropertyValue('--leader'))).toBe('')
  // Returning to the starting point must not turn an unset width into a saved pixel value.
  const next=(await handle.boundingBox())!,nx=next.x+next.width/2,ny=next.y+next.height/2
  await page.mouse.move(nx,ny);await page.mouse.down()
  await page.mouse.move(nx+16,ny-16);await page.mouse.move(nx,ny);await page.mouse.up()
  await expect.poll(()=>page.evaluate(()=>{const {leader,tall}=JSON.parse(localStorage.getItem('spool.layout')!);return [leader,tall]})).toEqual([null,584])
  await expect.poll(()=>shell.evaluate(el=>el.style.getPropertyValue('--leader'))).toBe('')
})
