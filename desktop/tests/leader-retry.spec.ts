import { expect, test } from './app'
import { calm, demo } from './demo'

for(const compact of [false,true])test('editing a refused question resumes at the selected word '+(compact?'after reopening the leader':'without taking focus'),async({page})=>{
  if(compact)await page.setViewportSize({width:585,height:430})
  let calls=0,refuse:()=>void
  await demo(page,{...calm,history:{turns:[],unreadable:0},get lead(){
    if(++calls===1)return new Promise((_,reject)=>{refuse=()=>reject(Error('The engine refused it.'))})
    return {status:'verified'}
  }})
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const message=page.getByRole('textbox',{name:'Message the leader'}),send=button('Send message'),work=button('Work')
  if(compact)await button('Show leader').click()
  const before='Earlier line\n'.repeat(16)+'Use ',after='\nLater line'.repeat(16)
  await message.focus()
  await page.keyboard.insertText(before+'blue'+after)
  const position=()=>message.evaluate((field:HTMLTextAreaElement)=>[field.selectionStart,field.selectionEnd,field.selectionDirection,field.scrollTop])
  await message.evaluate((field:HTMLTextAreaElement)=>{
    const end=field.value.indexOf('blue')+4
    field.setSelectionRange(end,end)
    field.scrollTop=(field.scrollHeight-field.clientHeight)/2
  })
  for(let i=0;i<4;i++)await page.keyboard.press('Shift+ArrowLeft')
  const saved=await position()
  expect(saved[3]).toBeGreaterThan(0)
  if(compact)await send.click()
  else await page.keyboard.press('Enter')
  await expect.poll(()=>calls).toBe(1)
  await expect(message).toHaveJSProperty('readOnly',true)
  await expect(message).toHaveValue('')
  if(compact){
    await page.keyboard.press('Escape')
    await expect(message).toHaveCount(0)
    await page.keyboard.press('ControlOrMeta+l')
    await expect(message).toBeFocused()
  }else await work.focus()
  refuse!()
  await expect(message).toHaveValue(before+'blue'+after)
  await expect(compact?message:work).toBeFocused()
  expect(await position()).toEqual(saved)
  await message.focus()
  await page.keyboard.insertText('green')
  await expect(message).toHaveValue(before+'green'+after)
  expect(calls).toBe(1)
  await send.click()
  await expect.poll(()=>calls).toBe(2)
  await expect(message).toBeEditable()
  await expect(message).toHaveValue('')
})

test('the selected passage can be shortened after the byte limit refuses a message',async({page})=>{
  let calls=0
  await demo(page,{...calm,get lead(){calls++;return null}})
  const message=page.getByRole('textbox',{name:'Message the leader'})
  await message.fill('Use '+'文'.repeat(2800)+' here')
  await message.evaluate((field:HTMLTextAreaElement)=>field.setSelectionRange(4,field.value.length-5))
  await message.press('Enter')
  await expect(page.getByRole('alert')).toContainText('8,192 bytes')
  await page.keyboard.insertText('blue')
  await page.keyboard.insertText(' ink')
  expect(await message.inputValue()).toBe('Use blue ink here')
  expect(calls).toBe(0)
})
