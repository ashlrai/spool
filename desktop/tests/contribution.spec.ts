import { expect, type Page } from '@playwright/test'
import { existsSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { visit } from './app'
import { test, type nativeBridge } from './native'
import type { Case, Operation } from '../src/types'

// Intercept only the operations that open system pickers. Native tests exercise
// the actual file replay, patch generation and no-overwrite write boundary.
async function contribution(page:Page,native:ReturnType<typeof nativeBridge>){
  type Frame={token:string;request:Operation}
  const calls:Frame[]=[]
  const picker={input:null as string|null,save:'ok' as 'ok'|'cancel'|'noGit',cancel:()=>{}}
  await page.exposeFunction('contributionDialog',async(frame:Frame)=>{
    calls.push(frame)
    const r=frame.request
    if(r.op==='checkCase')return picker.input?native.cli('community','check',picker.input):null
    if(r.op==='save'||r.op==='saveCheckedCase'){
      if(picker.save==='cancel')return new Promise<null>(resolve=>{picker.cancel=()=>resolve(null)})
      if(picker.save==='noGit')throw Error('Check that Git is installed and the challenge is open, or choose Save JSON.')
      return {file:'local-file'}
    }
    return native.invoke(frame)
  })
  await page.addInitScript(()=>{
    const shell=window as unknown as {contributionDialog:(frame:Frame)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:Frame)=>{
      if(command!=='dispatch')throw Error('Unknown command')
      return shell.contributionDialog(frame)
    }}})
  })
  await page.goto('/')
  const button=(name:string)=>page.getByRole('button',{name,exact:true})
  const dialog=page.getByRole('dialog',{name:'Verified contribution'})
  const saves=()=>calls.filter(({request:r})=>r.op==='saveCheckedCase'||r.op==='save')
  return {button,dialog,calls,picker,saves}
}

test('a public demo can export without a workspace and keep JSON available after a patch failure',async({native,page})=>{
  await page.setViewportSize({width:730,height:600})
  const {button,dialog,calls,picker,saves}=await contribution(page,native)
  await page.getByRole('button',{name:/Contribute to Spool/}).click()
  await page.locator('.challengeList button').first().click()
  await expect(page.getByRole('dialog').locator('.hint')).toContainText('four unsigned integers')
  await button('Run local example').click()
  await expect(dialog).toBeVisible()
  const packet:Case=JSON.parse(await dialog.locator('.packet').innerText())
  const request=(format:'json'|'patch')=>({token:'',request:{op:'saveCheckedCase',caseSha256:packet.case_sha256,format}})
  const save=button('Save JSON'), patch=button('Save contribution patch')
  picker.save='cancel'
  await save.click()
  await expect(save).toBeDisabled()
  await expect.poll(()=>saves()).toEqual([request('json')])
  await expect(patch).toBeDisabled()
  picker.cancel()
  await expect(save).toBeEnabled()
  await expect(dialog).not.toContainText('Saved verified JSON')
  picker.save='noGit'
  await patch.click()
  await expect(dialog.getByRole('alert')).toContainText('Git is installed')
  await expect(save).toBeEnabled()
  picker.save='ok'
  await patch.click()
  await expect(dialog).toContainText('Saved contribution patch.')
  expect(saves().slice(1)).toEqual([request('patch'),request('patch')])
  picker.save='ok'
  await save.click()
  await expect(dialog).toContainText('Saved verified JSON.')
  await expect(dialog.getByRole('alert')).toHaveCount(0)
  await expect.poll(()=>dialog.evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThanOrEqual(1)
  expect(saves().at(-1)).toEqual(request('json'))
  expect(calls.every(({token,request:r})=>!token&&['catalog','bootstrap','demo','saveCheckedCase'].includes(r.op))).toBe(true)
  expect(existsSync(join(native.root,'.spool'))).toBe(false)
})

test('an imported covered case can be saved as JSON without disclosing its path or offering a duplicate patch',async({native,page})=>{
  const {button,dialog,picker,saves}=await contribution(page,native)
  await page.getByRole('button',{name:/Contribute to Spool/}).click()
  await button('Check a case').click()
  await expect(dialog).toHaveCount(0)
  picker.input=join(native.root,'private-input.json')
  writeFileSync(picker.input,JSON.stringify({version:1,challenge:'alias-2',values:[2,3,4,9]}))
  await button('Check a case').click()
  await expect(dialog).toContainText('already covers')
  await expect(dialog).not.toContainText('private-input')
  await expect(button('Save contribution patch')).toHaveCount(0)
  await button('Save JSON').click()
  await expect(dialog).toContainText('Saved verified JSON.')
  const verified=native.cli('community','check',picker.input)
  expect(saves()).toEqual([{token:'',request:{op:'saveCheckedCase',caseSha256:verified.case_sha256,format:'json'}}])
})

for(const [challenge,values,head] of [
  ['alias-2',[2,3,4,9],['Result','Calls of A','Calls of B','Shared units']],
  ['checks-3',[9,3,7,8],['Result','Checks that run','Checks that do not']],
] as const)test(`the evidence of ${challenge} names what it counts`,async({native,page})=>{
  const {button,dialog,picker}=await contribution(page,native)
  picker.input=join(native.root,'case.json')
  writeFileSync(picker.input,JSON.stringify({version:1,challenge,values}))
  const {before,after,shared_units:shared}=native.cli('community','check',picker.input).evidence
  await page.getByRole('button',{name:/Contribute to Spool/}).click()
  await button('Check a case').click()
  await expect(dialog.locator('th')).toHaveText([...head])
  const row=(side:string,counts:number[],i:number)=>[side,...counts,...shared?[shared[i]]:[]].map(String)
  await expect(dialog.locator('td')).toHaveText([...row('Before',before,0),...row('After',after,1)])
})

test('a queued contribution continues to use the workspace and job receipt',async({native,page})=>{
  const {button,dialog,calls,saves}=await contribution(page,native)
  await button('Try offline').click()
  await visit(page,'Changes')
  await page.locator('table.jobs button').first().click()
  await button('Public case').click()
  await expect(dialog).toBeVisible()
  const exported=calls.find(({request:r})=>r.op==='export')!
  expect(exported.token).toBeTruthy()
  expect(exported.request).toHaveProperty('op','export')
  const id=(exported.request as {id:string}).id
  await button('Save JSON').click()
  await expect(dialog).toContainText('Saved verified JSON.')
  expect(saves()).toEqual([{token:exported.token,request:{op:'save',kind:'contribution',id}}])
  await button('Save contribution patch').click()
  await expect(dialog).toContainText('Saved contribution patch.')
  expect(saves()[1]).toEqual({token:exported.token,request:{op:'save',kind:'contributionPatch',id}})
})
