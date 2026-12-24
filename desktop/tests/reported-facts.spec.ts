import {expect,test} from './app'
import {calm,demo} from './demo'
import type {Operation} from '../src/types'

type Mock={demoFactory:(frame:{request:Operation})=>Promise<unknown>;reportedCalls:string[];reportedFail:boolean}
test('reported metadata stays local, scoped, and retains a draft through a transient read failure',async({page})=>{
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
  await open()
  await expect(drawer).toBeVisible()
  await expect(section.getByRole('heading',{name:'Reported account details',exact:true})).toBeVisible()
  await expect(choice.locator('option[value="claude"]')).toHaveCount(1)
  await choice.selectOption('claude')
  await expect(fee).toHaveValue('')
  await fee.fill('24.50')
  await section.getByLabel('Provider cap',{exact:true}).fill('100')
  await section.getByLabel('Cap period',{exact:true}).selectOption('monthly')
  await section.getByLabel('Cap enforcement',{exact:true}).selectOption('hard')
  await section.getByLabel('Reported provider state',{exact:true}).selectOption('disabled')
  await page.evaluate(()=>{(window as unknown as Mock).reportedCalls=[]})
  await save.click()
  await expect(section.getByText('Saved on this computer.')).toBeVisible()
  expect(await page.evaluate(()=>(window as unknown as Mock).reportedCalls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute'].includes(op)))).toEqual([])
  await close()
  const row=page.locator('[data-account="claude"]')
  await row.hover()
  await expect(page.locator('.accountTip')).toContainText('Reported monthly plan fee: USD 24.50')
  await expect(page.locator('.accountTip')).toContainText('Reported provider state: disabled')
  await expect(page.locator('.accountTip')).toContainText('5 hours')
  await page.reload();await install()
  await open();await choice.selectOption('claude');await expect(fee).toHaveValue('24.50')
  await choice.selectOption('openai');await expect(fee).toHaveValue('')
  await choice.selectOption('claude');await expect(fee).toHaveValue('24.50')
  await fee.fill('30')
  await page.evaluate(()=>{(window as unknown as Mock).reportedFail=true})
  await expect(section.getByText('Pool reading unavailable. Editing will resume when it returns.')).toBeVisible({timeout:15000})
  await expect(fee).toHaveValue('30');await expect(save).toBeDisabled()
  await page.evaluate(()=>{(window as unknown as Mock).reportedFail=false})
  await expect(save).toBeEnabled({timeout:15000});await expect(fee).toHaveValue('30')
  await section.getByRole('button',{name:'Clear',exact:true}).click()
  await expect(fee).toHaveValue('')
  const receipt=await page.evaluate(()=>({calls:(window as unknown as Mock).reportedCalls,keys:Object.keys(localStorage).filter(k=>k.startsWith('spool.reported-facts.v3:'))}))
  expect(receipt.keys).toEqual([])
  // Only background reads, no write or usage operation from these local controls.
  expect(receipt.calls.filter(op=>!['bootstrap','snapshot','outside','history','activity','compute'].includes(op))).toEqual([])
  await close();await page.reload();await open()
  await choice.selectOption('claude');await expect(fee).toHaveValue('')
})
