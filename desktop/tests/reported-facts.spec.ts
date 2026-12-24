import {expect,test} from './app'
import {calm,demo} from './demo'
import type {Operation} from '../src/types'

type Mock={demoFactory:(frame:{request:Operation})=>Promise<unknown>;reportedCalls:string[];reportedFail:boolean}
test('reported metadata stays local, scoped, and retains a draft through a transient read failure',async({page})=>{
  page.setDefaultTimeout(5000)
  await demo(page,calm)
  const install=()=>page.evaluate(()=>{
    const shell=window as unknown as Mock,original=shell.demoFactory
    shell.reportedCalls=[];shell.reportedFail=false
    shell.demoFactory=async frame=>{
      shell.reportedCalls.push(frame.request.op)
      if(shell.reportedFail&&frame.request.op==='snapshot')throw Error('Synthetic snapshot unavailable')
      return original(frame)
    }
  })
  await install()
  const open=()=>page.getByRole('button',{name:'Customize',exact:true}).click()
  const close=()=>page.getByRole('button',{name:'Close customize',exact:true}).click()
  const drawer=page.getByRole('complementary',{name:'Customize Spool',exact:true})
  const section=drawer.getByRole('region',{name:'Reported account details',exact:true})
  const choice=section.getByLabel('Account',{exact:true})
  const fee=section.getByLabel('Monthly plan fee')
  const save=section.getByRole('button',{name:'Save reported details'})
  await test.step('Choose a unique trusted account',async()=>{
    await open()
    await expect(drawer).toBeVisible()
    await expect(section.getByRole('heading',{name:'Reported account details',exact:true})).toBeVisible()
    await expect(choice.locator('option').filter({hasText:/^Claude subscription \(Subscription\)$/})).toHaveCount(1)
    await expect(choice.locator('option').filter({hasText:/^Codex subscription \(Subscription\)$/})).toHaveCount(1)
    await expect(choice.locator('option').filter({hasText:/^OpenAI organization \(Organization\)$/})).toHaveCount(1)
    expect(await choice.locator('option').evaluateAll(options=>options.every(o=>/^(|account:\d+)$/.test((o as HTMLOptionElement).value)))).toBe(true)
    await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000})
    await expect(fee).toHaveValue('')
  })
  await test.step('Save locally without a native write',async()=>{
    await fee.fill('24.50')
    await section.getByLabel('Provider cap',{exact:true}).fill('100')
    await section.getByLabel('Cap period',{exact:true}).selectOption('monthly')
    await section.getByLabel('Cap enforcement',{exact:true}).selectOption('hard')
    await section.getByLabel('Reported provider state',{exact:true}).selectOption('disabled')
    await page.evaluate(()=>{(window as unknown as Mock).reportedCalls=[]})
    await save.click()
    await expect(section.getByText('Saved on this computer.')).toBeVisible()
    expect(await page.evaluate(()=>(window as unknown as Mock).reportedCalls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute'].includes(op)))).toEqual([])
  })
  await test.step('Show reported facts beside the real limit',async()=>{
    await close()
    const row=page.locator('[data-account="claude"]')
    await row.hover()
    await expect(page.locator('.accountTip')).toContainText('Reported monthly plan fee: USD 24.50')
    await expect(page.locator('.accountTip')).toContainText('Reported provider state: disabled')
    await expect(page.locator('.accountTip')).toContainText('5 hours')
  })
  await test.step('Reload and separate same-ID subscription and organization',async()=>{
    await page.reload();await install()
    await open();await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('24.50')
    await choice.selectOption({label:'Codex subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('')
    await fee.fill('12');await save.click();await expect(section.getByText('Saved on this computer.')).toBeVisible()
    await choice.selectOption({label:'OpenAI organization (Organization)'},{timeout:5000});await expect(fee).toHaveValue('')
    await fee.fill('34');await save.click();await expect(section.getByText('Saved on this computer.')).toBeVisible()
    await choice.selectOption({label:'Codex subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('12')
    await choice.selectOption({label:'OpenAI organization (Organization)'},{timeout:5000});await expect(fee).toHaveValue('34')
    await section.getByRole('button',{name:'Clear',exact:true}).click();await expect(fee).toHaveValue('')
    await choice.selectOption({label:'Codex subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('12')
    await section.getByRole('button',{name:'Clear',exact:true}).click();await expect(fee).toHaveValue('')
    await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('24.50')
    await fee.fill('30')
  })
  await test.step('Preserve draft and block writes during a temporary read failure',async()=>{
    await page.evaluate(()=>{(window as unknown as Mock).reportedFail=true})
    await expect(section.getByText('Pool reading unavailable. Editing will resume when it returns.')).toBeVisible({timeout:15000})
    await expect(fee).toHaveValue('30');await expect(save).toBeDisabled()
    await page.evaluate(()=>{(window as unknown as Mock).reportedFail=false})
    await expect(save).toBeEnabled({timeout:15000});await expect(fee).toHaveValue('30')
  })
  await test.step('Clear exact record and verify after reload',async()=>{
    await section.getByRole('button',{name:'Clear',exact:true}).click()
    await expect(fee).toHaveValue('')
    const receipt=await page.evaluate(()=>({calls:(window as unknown as Mock).reportedCalls,keys:Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:'))}))
    expect(receipt.keys).toEqual([])
    // Only background reads, no write or usage operation from these local controls.
    expect(receipt.calls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute'].includes(op))).toEqual([])
    await close();await page.reload();await open()
    await choice.selectOption({label:'Claude subscription (Subscription)'},{timeout:5000});await expect(fee).toHaveValue('')
  })
})

test('an exact duplicate is unavailable without hiding a distinct account sharing its bare ID',async({page})=>{
  const accounts=calm.snapshot.accounts!
  const duplicate=accounts.find(a=>a.id==='openai'&&a.kind==='Subscription')!
  await demo(page,{...calm,snapshot:{...calm.snapshot,accounts:[...accounts,{...duplicate,name:'Other subscription'}]}})
  await page.getByRole('button',{name:'Customize',exact:true}).click()
  const section=page.getByRole('region',{name:'Reported account details',exact:true})
  const choice=section.getByLabel('Account',{exact:true})
  await expect(choice.locator('option').filter({hasText:/^OpenAI organization \(Organization\)$/})).toHaveCount(1)
  await expect(choice.locator('option').filter({hasText:/^Codex subscription \(Subscription\)$/})).toHaveCount(0)
  await expect(choice.locator('option').filter({hasText:/^Other subscription \(Subscription\)$/})).toHaveCount(0)
})

for(const failure of ['missing','rejected'] as const){
  test('reported details fail visibly without writing when the digest is '+failure,async({page})=>{
    await page.addInitScript(failure=>{
      if(failure==='missing')Object.defineProperty(Crypto.prototype,'subtle',{get:()=>undefined})
      else Object.defineProperty(SubtleCrypto.prototype,'digest',{value:()=>Promise.reject(Error('Private synthetic digest diagnostic'))})
    },failure)
    await demo(page,calm)
    await page.getByRole('button',{name:'Customize',exact:true}).click()
    const section=page.getByRole('region',{name:'Reported account details',exact:true})
    await section.getByLabel('Account',{exact:true}).selectOption({label:'Claude subscription (Subscription)'},{timeout:5000})
    await expect(section.getByRole('status')).toHaveText('This computer could not prepare a secure identity for the reported details. Nothing was changed.')
    await expect(section).not.toContainText('Private synthetic digest diagnostic')
    await expect(section.getByRole('button',{name:'Save reported details'})).toHaveCount(0)
    expect(await page.evaluate(()=>Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:')))).toEqual([])
  })
}
