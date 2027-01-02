import { expect, test, visit } from './app'
import { demo } from './demo'

test('phone access distinguishes configured leader preference from an answer',async({page})=>{
  await demo(page,{phone:{running:true,policy:{start:true,leaders:['codex','opus']},devices:[],address:null,error:null,pairing_expires_at:null}})
  await visit(page,'Phone access')
  const row=page.getByRole('dialog',{name:'Phone access'}).locator('.checkRow').filter({hasText:'Message the leader'})
  await expect(row).toContainText('First preference: GPT-6.3-Astra medium, with 1 more allowed.')
  await expect(row).toContainText('Who answered is shown in the conversation.')
  await expect(row).not.toContainText('Answered by')
  await expect(row).not.toContainText('Each message uses one call')
  await expect(row.getByRole('checkbox')).toBeChecked()
})

test('a single allowed leader does not claim a completed answer',async({page})=>{
  await demo(page,{phone:{running:true,policy:{start:true,leaders:['opus']},devices:[],address:null,error:null,pairing_expires_at:null}})
  await visit(page,'Phone access')
  const row=page.getByRole('dialog',{name:'Phone access'}).locator('.checkRow').filter({hasText:'Message the leader'})
  await expect(row).toContainText('First preference: Opus 5.6 high.')
  await expect(row).not.toContainText('more allowed')
  await expect(row).not.toContainText('Answered by')
})

test('phone access that cannot start is still on, says why, and keeps what was chosen',async({page})=>{
  const status={running:false,policy:{start:false,leaders:[]},devices:[],address:null,error:'port 8470 is in use',pairing_expires_at:null}
  await demo(page,{phone:status,phoneAccess:{...status,policy:null,error:null}})
  await visit(page,'Phone access')
  const sheet=page.getByRole('dialog',{name:'Phone access'}),start=sheet.getByRole('checkbox',{name:/Start work/})
  await expect(sheet.getByRole('alert')).toHaveText('Phone access is on, but no phone can reach it now: port 8470 is in use. Spool tries again every minute.')
  await expect(start).not.toBeChecked()
  await expect(sheet.getByRole('button',{name:'Turn on'})).toHaveCount(0)
  await sheet.getByRole('button',{name:'Turn off'}).click()
  await expect(sheet.getByRole('button',{name:'Turn on'})).toBeVisible()
  // Turned on again, it gives a phone no more than before.
  await expect(start).not.toBeChecked()
  await expect(sheet.getByRole('checkbox',{name:/Message the leader/})).not.toBeChecked()
})

test('while a changed pool file waits, phone access can be taken away and nothing more can be given',async({page})=>{
  const phone={id:'lost',name:'Old phone',login:null,chat:false,paired_at:1,seen_at:1},status={running:true,policy:{start:true,leaders:['opus']},devices:[phone],address:null,error:null,pairing_expires_at:null}
  await demo(page,{phone:status,phoneAccess:{...status,running:false,policy:null},phoneRevoke:{...status,devices:[]},
    bootstrap:{name:'Workshop',file:'/work/workshop/pool.json',token:'a'.repeat(64),access:{trusted:false,allIn:false,autoRefresh:false},changed:{higher:['codex']}}})
  await visit(page,'Phone access')
  const sheet=page.getByRole('dialog',{name:'Phone access'})
  await expect(sheet).toContainText('Your pool file changed. Until you allow the new version, a phone can only watch, write notes and pause.')
  await expect(sheet.getByRole('checkbox',{name:/Start work/})).toBeDisabled()
  await sheet.getByRole('button',{name:'Remove Old phone'}).click()
  await expect(sheet.getByRole('region',{name:'Paired phones'})).toHaveCount(0)
  await sheet.getByRole('button',{name:'Turn off'}).click()
  await expect(sheet.getByRole('button',{name:'Turn on'})).toBeDisabled()
  await expect(sheet.getByRole('alert')).toHaveCount(0)
})

for(const loss of ['exhausted','rotated','expired','paired'] as const)test('pairing status can recover an unavailable code without inventing a pairing: '+loss,async({page})=>{
  const at=1_790_000_000, expires=at+600
  let pairs=0,reads=0,fail=false
  const pair=()=>({link:'https://fixture.invalid/pair',address:'https://fixture.invalid',code:`synthetic-${pairs}`,expires_at:expires+(pairs-1)*600,qr:['01','10'],reachable:true,connect:null})
  const status={running:true,policy:{start:true,leaders:['opus']},devices:[] as {id:string;name:string;login:null;chat:false;paired_at:number;seen_at:number}[],address:'https://fixture.invalid',error:null,pairing_expires_at:null as number|null|undefined}
  await page.clock.install({time:at*1000})
  await page.exposeFunction('phoneFixture',({request:r}:{request:import('../src/types').Operation})=>{
    if(r.op==='phone'){reads++;if(fail)throw Error('Synthetic read unavailable');return status}
    if(r.op==='phonePair'){pairs++;return pair()}
    return null
  })
  // Retain the ordinary demo for every non-phone operation, and replace only the two synthetic reads.
  await demo(page,{phone:null,phonePair:null},at)
  await page.evaluate(()=>{
    const shell=window as unknown as {demoFactory:(frame:unknown)=>Promise<unknown>;phoneFixture:(frame:unknown)=>Promise<unknown>}
    const old=shell.demoFactory
    shell.demoFactory=(frame:unknown)=>['phone','phonePair'].includes((frame as {request:{op:string}}).request.op)?shell.phoneFixture(frame):old(frame)
  })
  await visit(page,'Phone access')
  const sheet=page.getByRole('dialog',{name:'Phone access'}), code=sheet.getByLabel('Pairing code'), qr=sheet.getByRole('img',{name:'QR code that opens the pairing page'})
  await expect(code).toHaveText('synthetic-1')
  await expect(qr).toBeVisible()
  expect(pairs).toBe(1)
  // The first returned code can be newer than the previously received status.
  await expect(sheet.getByRole('button',{name:'Make a new code'})).toHaveCount(0)
  status.pairing_expires_at=expires
  await page.clock.fastForward(3000)
  await expect.poll(()=>reads).toBeGreaterThan(1)
  await expect(code).toHaveText('synthetic-1')
  // A failed status read is not evidence that the current code no longer exists.
  fail=true;await page.clock.fastForward(3000);await expect.poll(()=>reads).toBeGreaterThan(2)
  await expect(code).toHaveText('synthetic-1');fail=false
  status.pairing_expires_at=undefined
  const before=reads;await page.clock.fastForward(3000);await expect.poll(()=>reads).toBeGreaterThan(before)
  await expect(code).toHaveText('synthetic-1')
  if(loss==='paired')status.devices=[{id:'synthetic-phone',name:'Fixture phone',login:null,chat:false,paired_at:at+10,seen_at:at+10}]
  status.pairing_expires_at=loss==='rotated'?expires+30:null
  if(loss==='expired')await page.clock.setFixedTime((at+601)*1000)
  await page.clock.fastForward(3000)
  if(loss==='paired'){
    await expect(sheet.getByRole('heading',{name:'Fixture phone is paired'})).toBeVisible()
    await expect(sheet.getByRole('button',{name:'Pair another phone'})).toBeVisible()
  }else{
    await expect(sheet.getByRole('heading',{name:loss==='expired'?'That code has expired':'That code is no longer available'})).toBeVisible()
    await expect(sheet.getByRole('button',{name:'Make a new code'})).toBeVisible()
    await expect(sheet.getByRole('heading',{name:'Fixture phone is paired'})).toHaveCount(0)
  }
  await expect(code).toHaveCount(0);await expect(qr).toHaveCount(0)
  expect(pairs).toBe(1)
  if(loss!=='paired'){
    await sheet.getByRole('button',{name:'Make a new code'}).click()
    await expect(code).toHaveText('synthetic-2')
    expect(pairs).toBe(2)
  }
})

for(const failure of ['status unavailable','connect delayed','pairing confirmed late'] as const)test('a pairing code expires locally even when '+failure,async({page})=>{
  const at=1_790_000_000,expires=at+8
  let pairs=0,reads=0,connecting=0,confirmed=false
  let finishConnect:(value:import('../src/types').PhoneLink)=>void=()=>{}
  const delayed=new Promise<import('../src/types').PhoneLink>(resolve=>{finishConnect=resolve})
  const status={running:true,policy:{start:true,leaders:['opus']},devices:[],address:'https://fixture.invalid',error:null,pairing_expires_at:expires}
  await page.clock.install({time:at*1000})
  await page.exposeFunction('expiryFixture',({request:r}:{request:import('../src/types').Operation})=>{
    if(r.op==='phone'){
      reads++
      if(confirmed)return {...status,pairing_expires_at:null,devices:[{id:'synthetic-phone',name:'Fixture phone',login:null,chat:false,paired_at:expires-1,seen_at:expires}]}
      if(reads>1)throw Error('Synthetic status unavailable')
      return status
    }
    if(r.op==='phonePair'){
      pairs++
      return {link:'https://fixture.invalid/pair',address:'https://fixture.invalid',code:`synthetic-${pairs}`,expires_at:expires+(pairs-1)*600,qr:['01','10'],reachable:failure!=='connect delayed'||pairs>1,connect:null}
    }
    if(r.op==='phoneConnect'){connecting++;return delayed}
    return null
  })
  await demo(page,{phone:null,phonePair:null,phoneConnect:null},at)
  // Unlike the frozen clock in demo(), advance real Date and timers together.
  await page.clock.setSystemTime(at*1000)
  await page.clock.pauseAt((at+1)*1000)
  await page.evaluate(()=>{
    const shell=window as unknown as {demoFactory:(frame:unknown)=>Promise<unknown>;expiryFixture:(frame:unknown)=>Promise<unknown>}
    const old=shell.demoFactory
    shell.demoFactory=(frame:unknown)=>['phone','phonePair','phoneConnect'].includes((frame as {request:{op:string}}).request.op)?shell.expiryFixture(frame):old(frame)
  })
  await visit(page,'Phone access')
  const sheet=page.getByRole('dialog',{name:'Phone access'}),code=sheet.getByLabel('Pairing code'),qr=sheet.getByRole('img',{name:'QR code that opens the pairing page'}),copy=sheet.getByRole('button',{name:'Copy link'}),fresh=sheet.getByRole('button',{name:'Make a new code'})
  if(failure==='connect delayed'){
    await sheet.getByRole('button',{name:'Connect',exact:true}).click()
    await expect.poll(()=>connecting).toBe(1)
    await expect(sheet.getByText('Connecting',{exact:true})).toBeVisible()
  }else{
    await expect(code).toHaveText('synthetic-1');await expect(qr).toBeVisible();await expect(copy).toBeVisible()
  }
  await page.clock.runFor(6999)
  expect(await page.evaluate(()=>Date.now())).toBe(expires*1000-1)
  await expect(fresh).toHaveCount(0)
  if(failure!=='connect delayed'){
    await expect.poll(()=>reads).toBeGreaterThan(1)
    await expect(code).toHaveText('synthetic-1');await expect(qr).toBeVisible();await expect(copy).toBeVisible()
  }
  await page.clock.runFor(1)
  expect(await page.evaluate(()=>Date.now())).toBe(expires*1000)
  await expect(sheet.getByRole('heading',{name:'That code has expired'})).toBeVisible({timeout:1500})
  await expect(code).toHaveCount(0);await expect(qr).toHaveCount(0);await expect(copy).toHaveCount(0)
  expect(pairs).toBe(1)
  if(failure==='pairing confirmed late'){
    // A later authoritative read still wins over the local expired display.
    confirmed=true;await page.clock.runFor(2500)
    await expect(sheet.getByRole('heading',{name:'Fixture phone is paired'})).toBeVisible()
    await expect(sheet.getByRole('button',{name:'Pair another phone'})).toBeVisible()
    await expect(fresh).toHaveCount(0);await expect(code).toHaveCount(0);await expect(qr).toHaveCount(0)
    expect(pairs).toBe(1)
    return
  }
  if(failure==='connect delayed'){
    await expect(fresh).toBeDisabled()
    finishConnect({address:'https://fixture.invalid',connected:true,approve:null})
    await expect(fresh).toBeEnabled()
    await expect(code).toHaveCount(0);await expect(qr).toHaveCount(0);await expect(copy).toHaveCount(0)
  }
  await expect(fresh).toBeEnabled()
  await fresh.focus();await expect(fresh).toBeFocused();await fresh.press('Enter')
  await expect(code).toHaveText('synthetic-2');await expect(qr).toBeVisible();await expect(copy).toBeVisible()
  expect(pairs).toBe(2)
})
