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
