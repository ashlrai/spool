import { join } from 'node:path'
import { expect, test } from './app'
import { calm, demo } from './demo'

const pictures=process.env.SPOOL_PICTURES

test('the leader identity follows its panel, inbox, orb and companion',async({page,context})=>{
  const snapshot=calm.snapshot
  await demo(page,{snapshot:{...snapshot,inbox:{...snapshot.inbox,entries:[{
    id:'leader-question',kind:'question',from:'leader',ask:'Is this ready?',why:'The leader asks.',waiting:0,answers:[],
  }]}}})
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  await expect(page.getByRole('complementary',{name:'Leader'})).toBeVisible()
  await button('Customize').click()
  await page.getByRole('textbox',{name:'Leader name'}).fill('North')
  await button('Compass').click()
  const panel=page.getByRole('complementary',{name:'North',exact:true})
  const avatar=(where:typeof panel)=>where.locator('.leaderAvatar')
  await expect(panel.getByRole('heading',{name:'North'})).toBeVisible()
  await expect(avatar(panel.locator('.leaderTitle'))).toHaveAttribute('data-avatar','compass')
  const inbox=page.locator('main').getByRole('region',{name:'Needs you'})
  await expect(inbox.getByText('North',{exact:true})).toBeVisible()
  await expect(avatar(inbox)).toHaveAttribute('data-avatar','compass')
  await button('Close customize').click()

  const companion=await context.newPage()
  await companion.addInitScript(()=>Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{
    invoke:async()=>({tip:'Spool: Ready',waits:false,threads:[]}),
  }}))
  await companion.setViewportSize({width:240,height:240})
  await companion.goto('/companion.html')
  await expect(companion.getByRole('img',{name:/Leader: North/})).toBeVisible()
  await expect(avatar(companion.locator('.companionLeader'))).toHaveAttribute('data-avatar','compass')
  await page.bringToFront()
  await button('Customize').click()
  const picture=await page.evaluate(()=>{
    const canvas=document.createElement('canvas'),ctx=canvas.getContext('2d')!
    canvas.width=canvas.height=10;ctx.fillStyle='tomato';ctx.fillRect(0,0,10,10)
    return canvas.toDataURL().split(',')[1]
  })
  const [chooser]=await Promise.all([page.waitForEvent('filechooser'),button('Choose an image').click()])
  await chooser.setFiles({name:'avatar.png',mimeType:'image/png',buffer:Buffer.from(picture,'base64')})
  const image=panel.locator('.leaderTitle .leaderAvatar img')
  await expect(image).toHaveAttribute('src',/^data:image\/png;base64,/)
  await expect.poll(()=>image.evaluate((el:HTMLImageElement)=>el.naturalWidth)).toBe(96)
  await expect(companion.locator('.companionLeader .leaderAvatar img')).toHaveAttribute('src',await image.getAttribute('src')??'')
  await button('Close customize').click()
  await page.reload()
  await expect(image).toBeVisible()
  await expect(panel.getByRole('textbox',{name:'Message North'})).toBeVisible()
  await button('Collapse leader to avatar').click()
  const orb=button('Open North')
  await expect(orb.locator('.leaderAvatar img')).toBeVisible()
  if(pictures)await page.screenshot({path:join(pictures,'Leader avatar.png')})
  await orb.click()
  await expect(panel).toBeVisible()
  if(pictures)await page.screenshot({path:join(pictures,'Leader popover.png')})

  await button('Customize').click()
  await page.getByRole('textbox',{name:'Leader name'}).fill('')
  await button('Default').click()
  await button('Close customize').click()
  await expect(page.getByRole('complementary',{name:'Leader'}).getByRole('heading',{name:'Leader',exact:true})).toBeVisible()
  await button('Close leader').click()
  await expect(button('Open leader').locator('img')).toHaveAttribute('src','/spool.svg')
  await expect(companion.locator('.companionLeader')).toHaveCount(0)
  await companion.close()
})

test('the leader collapses to a bounded movable orb, opens without resizing the page, and docks again',async({page})=>{
  await demo(page,calm)
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const panel=page.getByRole('complementary',{name:'Leader',exact:true}),orb=button('Open leader')
  const composer=page.getByRole('textbox',{name:'Message the leader'})
  const workbench=page.locator('.workbench')
  const before=(await workbench.boundingBox())!.width
  await composer.fill('A draft stays here')
  await button('Collapse leader to avatar').click()
  await expect(orb).toBeFocused()
  await expect(panel).toBeHidden()
  const expanded=(await workbench.boundingBox())!.width
  expect(expanded).toBeGreaterThan(before)
  const original=(await orb.boundingBox())!
  await page.mouse.move(original.x+24,original.y+24)
  await page.mouse.down()
  await page.mouse.move(840,410,{steps:10})
  await page.mouse.up()
  await expect(panel).toBeHidden()
  const moved=(await orb.boundingBox())!
  expect(moved.x).toBeLessThan(original.x-100)
  expect(moved.y).toBeLessThan(original.y-100)
  await orb.press('Enter')
  await expect(composer).toHaveValue('A draft stays here')
  await expect(composer).toBeFocused()
  expect((await workbench.boundingBox())!.width).toBe(expanded)
  await page.keyboard.press('Escape')
  await expect(orb).toBeFocused()

  await page.reload()
  await expect(orb).toBeVisible()
  expect(await orb.boundingBox()).toEqual(moved)
  await page.setViewportSize({width:585,height:430})
  const bounded=(await orb.boundingBox())!
  expect(bounded.x+bounded.width).toBeLessThanOrEqual(577)
  expect(bounded.y+bounded.height).toBeLessThanOrEqual(422)
  await orb.click()
  const popup=(await panel.boundingBox())!
  expect(popup.x+popup.width).toBeLessThanOrEqual(585)
  expect(popup.y+popup.height).toBeLessThanOrEqual(430)
  await page.setViewportSize({width:1440,height:930})
  await button('Dock leader in sidebar').click()
  await expect(orb).toHaveCount(0)
  await expect(panel).toBeVisible()
  expect((await workbench.boundingBox())!.width).toBe(before)
  await page.reload()
  await expect(panel).toBeVisible()
  await button('Collapse leader to avatar').click()
  expect(await orb.boundingBox()).toEqual(moved)
  await orb.press('ArrowLeft')
  expect((await orb.boundingBox())!.x).toBe(moved.x-16)
})

test('the avatar chat keeps its title controls reachable when focused content overflows',async({page})=>{
  await page.setViewportSize({width:1440,height:930})
  await page.addInitScript(()=>{
    if(localStorage.getItem('spool.layout'))return
    localStorage.setItem('spool.layout',JSON.stringify({tall:360,prompts:Array.from({length:6},(_,i)=>'Prompt '+i+' '+('with a long description '.repeat(6)))}))
  })
  await demo(page,{...calm,history:{turns:[],unreadable:0}})
  const panel=page.getByRole('complementary',{name:'Leader',exact:true}),composer=page.getByRole('textbox',{name:'Message the leader'})
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const orb=button('Open leader')
  const drag=async(x:number,y:number)=>{
    const b=(await orb.boundingBox())!
    await page.mouse.move(b.x+b.width/2,b.y+b.height/2)
    await page.mouse.down();await page.mouse.move(x,y,{steps:12});await page.mouse.up()
    await expect(panel).toBeHidden()
  }
  const reachable=async()=>{
    await expect.poll(()=>panel.evaluate(el=>{
      const panel=el.getBoundingClientRect()
      const title=el.querySelector('.leaderTitle')!
      return panel.x>=0&&panel.y>=0&&panel.right<=innerWidth+1&&panel.bottom<=innerHeight+1&&
        ['Dock leader in sidebar','Close leader'].every(name=>{
          const button=title.querySelector('[aria-label="'+name+'"]')
          if(!button)return false
          const r=button.getBoundingClientRect(),hit=document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)
          return r.width>0&&r.height>0&&r.x>=panel.x&&r.right<=panel.right&&r.y>=panel.y&&r.bottom<=panel.bottom&&!!hit&&button.contains(hit)
        })
    })).toBe(true)
  }
  await button('Collapse leader to avatar').click()
  await drag(1416,24)
  await orb.press('Enter')
  await expect(composer).toBeFocused()
  await expect.poll(()=>panel.evaluate(el=>el.scrollHeight>el.clientHeight)).toBe(true)
  await panel.evaluate(el=>{el.scrollTop=el.scrollHeight})
  await reachable()
  await composer.fill('A draft stays here')
  await button('Close leader').click()
  await expect(orb).toBeFocused()
  await orb.press('Enter')
  await expect(composer).toHaveValue('A draft stays here')
  await page.setViewportSize({width:585,height:430})
  await reachable()
  await page.evaluate(()=>document.documentElement.dataset.theme='dark')
  await reachable()
  await page.keyboard.press('Escape')
  await expect(orb).toBeFocused()
  await drag(292,24)
  await orb.press('Enter')
  await reachable()
  await expect(composer).toHaveValue('A draft stays here')
  await button('Dock leader in sidebar').click()
  await expect(orb).toHaveCount(0)
  await expect(panel).toBeVisible()
})

test('the top bar opens the right sidebar from the avatar or its chat and keeps the draft',async({page})=>{
  await demo(page,calm)
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const message=page.getByRole('textbox',{name:'Message the leader'}),pageWidth=()=>page.locator('.workbench').evaluate(el=>el.clientWidth)
  await message.fill('Review this before sending')
  const width=await pageWidth()
  for(const opened of [false,true]){
    await button('Collapse leader to avatar').click()
    if(opened)await button('Open leader').click()
    expect(await pageWidth()).toBeGreaterThan(width)
    await page.locator('.topbar').getByRole('button',{name:/Show leader/}).click()
    await expect(message).toBeFocused()
    await expect(message).toHaveValue('Review this before sending')
    expect(await pageWidth()).toBe(width)
    const panel=(await page.getByRole('complementary',{name:'Leader'}).boundingBox())!
    expect(panel.x+panel.width).toBe(page.viewportSize()!.width)
    await expect(button('Open leader')).toHaveCount(0)
  }
})

for(const side of ['left','bottom','float'] as const)
test('a leader that was '+(side==='float'?'floating docks at the right':'at the '+side+' comes back there')+' after it was an avatar',async({page})=>{
  await page.addInitScript(side=>{if(!localStorage.getItem('spool.layout'))localStorage.setItem('spool.layout',JSON.stringify({side}))},side)
  await demo(page,calm)
  const shell=page.locator('.shell'),message=page.getByRole('textbox',{name:'Message the leader'})
  await expect(message).toBeEditable()
  await page.getByRole('button',{name:'Collapse leader to avatar',exact:true}).click()
  await expect(shell).toHaveClass(/leaderUndocked/)
  await page.locator('.topbar').getByRole('button',{name:/Show leader/}).click()
  await expect(message).toBeFocused()
  await expect(shell).toHaveClass({left:/leaderLeft/,bottom:/leaderBottom/,float:/^shell showLeader$/}[side])
  // The place is kept for the next start too.
  await page.reload()
  await expect(message).toBeEditable()
  await expect(shell).toHaveClass({left:/leaderLeft/,bottom:/leaderBottom/,float:/^shell showLeader$/}[side])
})

test('the floating avatar keeps its chosen size and stays inside a smaller window',async({page})=>{
  await demo(page,calm)
  const button=(name:string)=>page.getByRole('button',{name,exact:true}),orb=button('Open leader')
  await button('Collapse leader to avatar').click()
  expect((await orb.boundingBox())!.width).toBe(48)
  await orb.press('ArrowLeft')
  await button('Customize').click()
  const large=page.getByRole('group',{name:'Avatar size'}).getByRole('button',{name:'64 px'})
  await expect(large).toBeVisible()
  await large.press('Enter')
  await expect(large).toHaveAttribute('aria-pressed','true')
  await button('Close customize').click()
  await page.reload()
  await page.setViewportSize({width:585,height:430})
  const rect=(await orb.boundingBox())!
  expect([rect.width,rect.height]).toEqual([64,64])
  expect(rect.x+rect.width).toBeLessThanOrEqual(577)
  expect(rect.y+rect.height).toBeLessThanOrEqual(422)
  await orb.press('ArrowLeft')
  expect((await orb.boundingBox())!.x).toBe(rect.x-16)
  await orb.click()
  await expect(page.getByRole('textbox',{name:'Message the leader'})).toBeFocused()
})

for(const [side,width,height,inbox] of [
  ['right',585,430,false],['right',1440,740,false],['float',1440,930,false],['bottom',1440,930,false],
  ['bottom',900,640,true],['bottom',585,430,true],
] as const)
test('the leader keeps message controls in reach at '+width+' × '+height+' ('+side+')',async({page})=>{
  await page.setViewportSize({width,height})
  await page.addInitScript(side=>localStorage.setItem('spool.layout',JSON.stringify({
    side,tall:360,low:240,prompts:Array.from({length:6},(_,i)=>'Prompt '+i+' '+('with a long description '.repeat(6))),
  })),side)
  await demo(page,{...inbox?{}:calm,history:{turns:[],unreadable:0}})
  if(width<1140)await page.getByRole('button',{name:'Show leader'}).click()
  const panel=page.getByRole('complementary',{name:'Leader'}),message=panel.getByRole('textbox',{name:'Message the leader'})
  await expect(message).toBeEditable()
  if(inbox){
    await expect(panel.getByRole('region',{name:'Needs you'})).toBeVisible()
    await page.keyboard.press('ControlOrMeta+l')
    await expect(message).toBeFocused()
  }
  await expect(message).toHaveAccessibleDescription('Use your keyboard’s dictation, then review and send.')
  // Visibility alone passes even when an ancestor clips Send.
  await expect.poll(()=>panel.evaluate(el=>{
    const pane=el.getBoundingClientRect()
    return ['.leaderTitle','#leader-message','#leader-model','.send','#leader-dictation'].filter(selector=>{
      const child=el.querySelector(selector)!,r=child.getBoundingClientRect()
      return r.top<Math.max(0,pane.top)||r.bottom>Math.min(innerHeight,pane.bottom)||
        !child.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))
    })
  })).toEqual([])
  if(side!=='right'){
    const grip=panel.getByRole('separator',{name:'Resize leader'})
    await panel.evaluate(el=>{el.scrollTop=el.scrollHeight})
    await expect(grip).toBeInViewport({ratio:1})
    const p=(await panel.boundingBox())!,r=(await grip.boundingBox())!
    expect(Math.abs(side==='float'?r.y+r.height-p.y-p.height:r.y-p.y)).toBeLessThanOrEqual(1)
  }
  await message.fill('Draft')
  await expect(panel.getByRole('button',{name:'Send message'})).toBeEnabled()
})

test('a changed pool explains why the leader cannot chat and leaves approval with the person',async({page})=>{
  let allowed=0
  await demo(page,{...calm,bootstrap:{name:'Workshop',file:'/work/workshop/pool.json',token:'a'.repeat(64),
    access:{trusted:false,allIn:false,autoRefresh:false},changed:{higher:['opus']}},get allow(){allowed++;return null}})
  const panel=page.getByRole('complementary',{name:'Leader'})
  await expect(page.getByRole('button',{name:'Allow this version'})).toBeVisible()
  await expect(panel).toContainText('Review the pool file on Home')
  await expect(panel).not.toContainText('Ask about your fleet')
  await expect(panel.getByRole('textbox',{name:'Message the leader'})).toHaveCount(0)
  expect(allowed).toBe(0)
})

for(const compact of [false,true])
test('reopening the leader keeps '+(compact?'the selection after Escape':'the caret after Hide leader'),async({page})=>{
  if(compact)await page.setViewportSize({width:585,height:430})
  await demo(page,calm)
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const message=page.getByRole('textbox',{name:'Message the leader'})
  if(compact)await button('Show leader').click()
  const draft='Review the draft.\nUse blue'
  await message.fill(draft)
  // Move before the last word, or select it for replacement.
  for(let i=0;i<4;i++)await page.keyboard.press(compact?'Shift+ArrowLeft':'ArrowLeft')
  if(compact)await page.keyboard.press('Escape')
  else await button('Hide leader').click()
  await expect(button('Show leader')).toBeFocused()
  if(compact)await page.keyboard.press('ControlOrMeta+l')
  else await button('Show leader').click()
  await expect(message).toBeFocused()
  await expect(message).toHaveValue(draft)
  await page.keyboard.insertText(compact?'green':'dark ')
  await expect(message).toHaveValue('Review the draft.\nUse '+(compact?'green':'dark blue'))
})

test('the last line of a long Leader draft stays in view when reopened',async({page})=>{
  await page.setViewportSize({width:585,height:430})
  await demo(page,calm)
  const show=page.getByRole('button',{name:'Show leader',exact:true})
  const message=page.getByRole('textbox',{name:'Message the leader'})
  const lastLine=()=>message.evaluate(field=>
    field.scrollHeight-field.scrollTop-field.clientHeight<parseFloat(getComputedStyle(field).lineHeight))
  await show.click()
  await expect(message).toBeFocused()
  await page.keyboard.insertText('Earlier line\n'.repeat(24)+'Use blue')
  for(let i=0;i<4;i++)await page.keyboard.press('Shift+ArrowLeft')
  await expect.poll(lastLine).toBe(true)
  await page.getByRole('button',{name:'Close leader'}).click()
  await show.click()
  await expect(message).toBeFocused()
  await expect.poll(lastLine).toBe(true)
})

for(const action of ['paste','drop'])
test('the leader keeps the selected text and explains a file '+action,async({page})=>{
  await page.setViewportSize({width:585,height:430})
  let sent=0
  if(action==='drop')await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({side:'bottom',low:240})))
  await demo(page,{...action==='drop'?{}:calm,history:{turns:[],unreadable:0},get lead(){sent++;return null}})
  await page.getByRole('button',{name:'Show leader',exact:true}).click()
  const box=page.getByRole('textbox',{name:'Message the leader'}),notice=page.locator('.composer').getByRole('status')
  await box.fill('Check this word')
  for(let i=0;i<4;i++)await page.keyboard.press('Shift+ArrowLeft')
  // A copied picture can carry fallback text. Keep the test independent of the system clipboard.
  const paste=(picture:boolean)=>box.evaluate((field,picture)=>{
    const data=new DataTransfer()
    data.setData('text/plain','other text')
    if(picture)data.items.add(new File(['fixture'],'sample.png',{type:'image/png'}))
    return field.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  },picture)
  if(action==='paste')expect(await paste(true),'the fallback must not overwrite the selection').toBe(false)
  else await box.drop({files:{name:'notes.txt',mimeType:'text/plain',buffer:Buffer.from('fixture')}})
  await expect(notice).toContainText('Files can’t be attached')
  await expect(page.locator('#leader-dictation')).toBeInViewport({ratio:1})
  await expect(box).toBeFocused()
  await expect(box).toHaveValue('Check this word')
  expect(await paste(false),'ordinary text can still be pasted').toBe(true)
  await page.keyboard.insertText('draft')
  await expect(box).toHaveValue('Check this draft')
  await expect(notice).toBeEmpty()
  expect(sent).toBe(0)
})

test('what was copied from a spreadsheet or a document goes into the question, and a picture with a name does not',async({page})=>{
  await demo(page,{...calm,history:{turns:[],unreadable:0}})
  const box=page.getByRole('textbox',{name:'Message the leader'}),notice=page.locator('.composer').getByRole('status')
  // Each comes with a picture too. `true` says that the page leaves the text to the browser, which puts it in.
  const paste=(kinds:Record<string,string>)=>box.evaluate((field,kinds)=>{
    const data=new DataTransfer()
    for(const [kind,text] of Object.entries(kinds))data.setData(kind,text)
    data.items.add(new File(['fixture'],'copied.png',{type:'image/png'}))
    return field.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  },kinds)
  const picture='<meta charset="utf-8"><img src="https://example.com/chart.png" alt="A chart">'
  expect(await paste({'text/plain':'Job\tDays\nexport\t3','text/html':'<table><tr><td>Job<td>Days<tr><td>export<td>3</table>'})).toBe(true)
  expect(await paste({'text/plain':'Keep the order.','text/html':'<p>Keep the <b>order</b>.</p>'+picture})).toBe(true)
  expect(await paste({'text/plain':'Keep the order.','text/rtf':'{\\rtf1 Keep the order.}'})).toBe(true)
  await expect(notice).toBeEmpty()
  expect(await paste({'text/plain':'https://example.com/chart.png','text/html':picture})).toBe(false)
  await expect(notice).toContainText('Files can’t be attached')
  expect(await paste({'text/plain':' ','text/html':'<p> </p>'+picture,'text/rtf':'{\\rtf1 }'})).toBe(false)
})
