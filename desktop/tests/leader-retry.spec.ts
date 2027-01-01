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

for(const long of [false,true])test('a '+(long?'long':'short')+' refusal leaves the Leader composer uncovered',async({page})=>{
  await page.setViewportSize({width:320,height:640})
  // A long alert can also reach the left panel after the window expands.
  if(long)await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({side:'left'})))
  let calls=0
  const reason='The engine refused it.'+(long?' More about the refusal.'.repeat(12):'')
  await demo(page,{...calm,history:{turns:[],unreadable:0},get lead(){calls++;throw Error(reason)}})
  const message=page.getByRole('textbox',{name:'Message the leader'}),alert=page.getByRole('alert')
  await page.getByRole('button',{name:'Show leader',exact:true}).click()
  await expect(message).toBeFocused()
  await page.keyboard.insertText('Use blue')
  for(let i=0;i<4;i++)await page.keyboard.press('Shift+ArrowLeft')
  await page.keyboard.press('Enter')
  await expect(alert).toContainText(reason)
  await expect(message).toHaveValue('Use blue')
  for(const [width,height] of [[320,640],[320,430],[585,430],[1140,640],[1440,930],[320,640]]){
    await page.setViewportSize({width,height})
    // A corner of the alert can cover the hint without hiding its center.
    await expect.poll(()=>alert.evaluate(el=>{
      const a=el.getBoundingClientRect()
      return ['#leader-message','#leader-model','.send','#leader-dictation','.leader .disclosure summary'].filter(selector=>{
        const child=document.querySelector(selector)!,r=child.getBoundingClientRect()
        return r.top<0||r.bottom>innerHeight||r.left<0||r.right>innerWidth||
          !child.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))||
          (r.top<a.bottom&&a.top<r.bottom&&r.left<a.right&&a.left<r.right)
      })
    })).toEqual([])
    await expect(alert.getByRole('button',{name:'Dismiss'})).toBeInViewport({ratio:1})
    await expect(message).toBeFocused()
  }
  await page.keyboard.insertText('green')
  await expect(message).toHaveValue('Use green')
  await alert.getByRole('button',{name:'Dismiss'}).click()
  await expect(alert).toHaveCount(0)
  expect(calls).toBe(1)
})
