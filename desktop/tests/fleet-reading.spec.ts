import { expect, home, test } from './app'
import { calm } from './demo'
import type { Operation } from '../src/types'

for(const outcome of ['slow','rejected'] as const)test('an unsettled first fleet read explains the wait without starting another read: '+outcome,async({page})=>{
  const calls:Operation[]=[]
  let complete!:()=>void
  const gate=new Promise<void>(resolve=>{complete=resolve})
  const workspace={name:'Synthetic factory',file:'/fixture/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:false,autoRefresh:false}}
  await page.clock.install()
  await page.exposeFunction('fleetFixture',async({request:r}:{request:Operation})=>{
    calls.push(r)
    if(r.op==='bootstrap'){
      if(calls.filter(c=>c.op==='bootstrap').length>1)await gate
      return workspace
    }
    if(r.op==='snapshot'){
      if(outcome==='rejected'&&calls.filter(c=>c.op==='snapshot').length===1)throw Error('Synthetic failed read')
      await gate
      return {...calm.snapshot,as_of:Math.floor(Date.now()/1000)}
    }
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    return null
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {fleetFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.fleetFixture(frame)}})
  })
  await page.goto('/')
  try{
    await expect.poll(()=>calls.filter(c=>c.op==='snapshot').length).toBe(1)
    if(outcome==='slow'){
      await expect(page.getByText('Reading fleet…')).toBeVisible()
      await page.clock.fastForward(31_000)
      await expect(page.getByText('The fleet read has not returned. Current status is unknown; the original read is still pending.')).toBeVisible({timeout:1500})
    }else{
      await expect(page.getByText('Synthetic failed read',{exact:true})).toBeVisible({timeout:1500})
    }
    await page.clock.fastForward(60_000)
    expect(calls.filter(c=>c.op==='snapshot')).toHaveLength(1)
    await expect(page.locator('.systemState')).toHaveCount(0)
  }finally{complete()}
  await page.clock.fastForward(5000)
  if(outcome==='rejected')await expect.poll(async()=>{await page.clock.fastForward(5000);return calls.filter(c=>c.op==='snapshot').length}).toBeGreaterThan(1)
  await expect(home(page)).toBeVisible()
  await expect(page.getByText('The fleet read has not returned. Current status is unknown; the original read is still pending.')).toHaveCount(0)
})

test('a pending old factory read cannot label or replace a newly selected factory',async({page})=>{
  let oldDone!:()=>void,newDone!:()=>void
  const oldGate=new Promise<void>(resolve=>{oldDone=resolve}),newGate=new Promise<void>(resolve=>{newDone=resolve})
  const one={name:'First synthetic factory',file:'/fixture/first/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:false,autoRefresh:false}}
  const two={...one,name:'Second synthetic factory',file:'/fixture/second/pool.json',token:'b'.repeat(64)}
  const reads:string[]=[]
  await page.clock.install()
  await page.exposeFunction('fleetFixture',async({token,request:r}:{token:string;request:Operation})=>{
    if(r.op==='bootstrap')return one
    if(r.op==='choose')return two
    if(r.op==='factories')return []
    if(r.op==='snapshot'){
      reads.push(token)
      await (token===one.token?oldGate:newGate)
      return {...calm.snapshot,pool_sha256:token,as_of:Math.floor(Date.now()/1000)}
    }
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    return null
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {fleetFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.fleetFixture(frame)}})
  })
  await page.goto('/')
  try{
    await expect.poll(()=>reads).toEqual([one.token])
    await page.clock.fastForward(20_000)
    await page.getByRole('button',{name:'Switch factory',exact:true}).click()
    await page.getByRole('button',{name:/Open an existing pool/}).click()
    await expect.poll(()=>reads).toEqual([one.token,two.token])
    await page.clock.fastForward(15_000) // Past the old deadline, before the new one.
    await expect(page.getByText('Reading fleet…')).toBeVisible()
    await expect(page.getByText('Still reading fleet')).toHaveCount(0)
    newDone()
    await expect(home(page)).toBeVisible()
    oldDone()
    await page.clock.fastForward(5000)
    await expect(page.getByRole('button',{name:'Switch factory',exact:true})).toContainText(two.name)
    await expect(home(page)).toBeVisible()
    await expect(page.getByText('Still reading fleet')).toHaveCount(0)
    expect(reads.filter(t=>t===one.token)).toHaveLength(1)
  }finally{oldDone();newDone()}
})

for(const outcome of ['read','rejected','pending','becomes-hidden'] as const)test('a hidden startup makes one offline reading, not hidden retries or live probes: '+outcome,async({page})=>{
  const calls:Operation[]=[]
  let complete!:()=>void
  const gate=new Promise<void>(resolve=>{complete=resolve})
  const waits=outcome==='pending'||outcome==='becomes-hidden'
  const workspace={name:'Hidden synthetic factory',file:'/fixture/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:false,autoRefresh:true}}
  await page.clock.install()
  await page.exposeFunction('fleetFixture',async({request:r}:{request:Operation})=>{
    calls.push(r)
    if(r.op==='bootstrap')return workspace
    if(r.op==='snapshot'){
      if(calls.filter(c=>c.op==='snapshot').length===1){
        if(outcome==='rejected')throw Error('Synthetic hidden read failed')
        if(waits)await gate
      }
      return {...calm.snapshot,live:false,as_of:Math.floor(Date.now()/1000)}
    }
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='compute')return {version:1,as_of:Math.floor(Date.now()/1000),pool_sha256:calm.snapshot.pool_sha256,machines:{}}
    return null
  })
  await page.addInitScript(hidden=>{
    const shell=window as unknown as {fleetFixture:(frame:unknown)=>Promise<unknown>;fixtureHidden:boolean}
    shell.fixtureHidden=hidden
    Object.defineProperty(document,'hidden',{get:()=>shell.fixtureHidden})
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.fleetFixture(frame)}})
  },outcome!=='becomes-hidden')
  await page.goto('/')
  await expect.poll(()=>calls.filter(c=>c.op==='snapshot').length,{timeout:2000}).toBe(1)
  try{
    if(outcome==='becomes-hidden')await page.evaluate(()=>{
      (window as unknown as {fixtureHidden:boolean}).fixtureHidden=true
      document.dispatchEvent(new Event('visibilitychange'))
    })
    if(outcome==='read')await expect(home(page)).toBeVisible()
    else if(outcome==='rejected')await expect(page.getByText('Synthetic hidden read failed',{exact:true})).toBeVisible()
    await page.clock.fastForward(65_000)
    if(waits){
      await expect(page.getByText('Still reading fleet')).toBeVisible()
      expect(calls.filter(c=>c.op==='snapshot')).toHaveLength(1)
      complete()
      await expect(home(page)).toBeVisible()
      await page.clock.fastForward(5000)
    }
    const hidden=calls.filter(c=>c.op==='snapshot')
    expect(hidden).toHaveLength(1)
    expect(hidden[0]).toMatchObject({op:'snapshot',refresh:false,since:0})
  }finally{complete()}
  await page.evaluate(()=>{
    (window as unknown as {fixtureHidden:boolean}).fixtureHidden=false
    document.dispatchEvent(new Event('visibilitychange'))
  })
  await expect.poll(()=>calls.filter(c=>c.op==='snapshot'&&!c.refresh).length).toBeGreaterThan(1)
  await expect.poll(()=>calls.filter(c=>c.op==='snapshot'&&c.refresh).length).toBe(1)
  await expect(home(page)).toBeVisible()
})
