import { expect, test } from './app'
import { calm } from './demo'
import type { Operation } from '../src/types'

for(const outcome of ['success','failure'] as const)test('Live keeps the first activity read across queue recovery: '+outcome,async({page})=>{
  const {snapshot:s}=calm,now=s.as_of
  await page.clock.install({time:(now-60)*1000})
  await page.clock.pauseAt(now*1000)
  await page.addInitScript(({s,now,outcome})=>{
    const shell=window as unknown as {requests:Operation[]}
    shell.requests=[]
    const reports='abcde'.split('').map(x=>({id:'codex:'+x.repeat(64),mark:'codex',tool:'Codex',source:'owner_local',observed_at:now+9,until:now+129,working:true}))
    let reads=0
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:async(_:string,{request:r}:{request:Operation})=>{
      shell.requests.push(r)
      const at=Date.now()/1000
      if(r.op==='bootstrap')return {name:'Synthetic factory',file:'/fixture/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:false,autoRefresh:false}}
      if(r.op==='snapshot'){
        if(at===now)return {...s,as_of:now-31,live:false}
        if(at<now+14)throw Error('Synthetic failed ledger read')
        return {...s,as_of:at,live:false,queue:{...s.queue,consumer_active:false,kept:null,counts:{},jobs:[],away:[]}}
      }
      if(r.op==='history')return {turns:[],unreadable:0}
      if(r.op==='outside')return {on:true,sessions:[],reported_cloud:at>=now+10?reports:[]}
      if(r.op==='activity'){
        if(r.minutes===60){
          const read=++reads
          await new Promise(resolve=>setTimeout(resolve,6000))
          if(read===1&&outcome==='failure')throw Error('Synthetic activity failure')
        }
        return {as_of:at,since:at-r.minutes*60,runs:[],unreadable:0,truncated:false,hands_stopped:false}
      }
      return null
    }}})
  },{s,now,outcome})
  await page.goto('/')
  const state=page.locator('.systemState'),live=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true})
  await expect(state).toHaveText('Unknown')
  await page.clock.fastForward(4000)
  await expect(state).toContainText('Ledger read unavailable')
  await page.clock.fastForward(6000)
  await expect(page.getByRole('region',{name:'Last observed work'})).toBeVisible()
  await expect(page.locator('.bead.cloudActivity')).toHaveCount(5)
  await expect(live.locator('.badge')).toHaveCount(0)
  await live.click()
  const lead=page.locator('.liveView .lead'),reports=page.getByRole('region',{name:'Outside Spool activity'}).getByRole('listitem')
  await expect(lead).toHaveText('Reading recent work…')
  await expect(reports).toHaveCount(5)
  // The queue recovers four seconds into a six-second Live read. Only its polling pace changed.
  await page.clock.fastForward(4000)
  await expect(state).toHaveText('Idle')
  await page.clock.fastForward(2000)
  await expect(lead).toHaveText(outcome==='failure'?'No reading yet':'No Spool calls at work',{timeout:1500})
  const requests=await page.evaluate(()=>(window as unknown as {requests:Operation[]}).requests)
  expect(requests.filter(r=>r.op==='activity'&&r.minutes===60)).toHaveLength(1)
  expect(requests.filter(r=>r.op==='snapshot'&&r.refresh||r.op==='work')).toEqual([])
  if(outcome==='failure'){
    await expect(page.getByRole('alert')).toContainText('Synthetic activity failure')
    await page.clock.fastForward(8000)
    await page.clock.fastForward(6000)
    await expect(lead).toHaveText('No Spool calls at work')
    await expect(page.getByRole('alert')).toHaveCount(0)
  }
  await expect(page.getByRole('region',{name:'Calls',exact:true})).toBeVisible()
  await expect(reports).toHaveCount(5)
})
