import { expect, test } from './app'
import { demo } from './demo'

const small={width:585,height:430}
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
  // A focused field can still be below the panel or behind its sticky title.
  await expect.poll(()=>panel.evaluate(el=>['#leader-message','#leader-model','.send','#leader-dictation'].filter(selector=>{
    const child=el.querySelector(selector)!,r=child.getBoundingClientRect(),pane=el.getBoundingClientRect()
    return r.top<pane.top||r.bottom>pane.bottom||!child.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))
  }))).toEqual([])
  await expect(message).toBeFocused()
  await page.keyboard.insertText('green')
  await expect(message).toHaveValue(resize?'Use green':'green')
  await expect(button('Send message')).toBeEnabled()
})
