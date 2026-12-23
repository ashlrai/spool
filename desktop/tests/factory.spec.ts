import { type Page } from '@playwright/test'
import { expect, test } from './app'
import type { Factory, Operation } from '../src/types'

// Stop at the typed bridge. Folder pickers and all account operations belong
// to the native process. Returning null simulates cancel without writing files.
async function openFactory(page:Page){
  const requests:Factory[]=[]
  const unexpected:string[]=[]
  page.on('pageerror',error=>unexpected.push(error.message))
  await page.exposeFunction('fixtureDispatch',({request}:{request:Operation})=>{
    if(request.op==='bootstrap')return null
    if(request.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(request.op==='outside')return {on:false,sessions:[]}
    if(request.op==='create'){requests.push(request.factory);return null}
    unexpected.push(request.op)
    return null
  })
  await page.addInitScript(()=>{
    const bridge=window as unknown as {fixtureDispatch:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return bridge.fixtureDispatch(frame)
    }}})
  })
  await page.goto('/')
  await page.getByRole('button',{name:/^Create a factory/}).click()
  const dialog=page.getByRole('dialog')
  const choose=dialog.getByRole('button',{name:'Choose location'})
  const check=(name:RegExp)=>dialog.getByRole('checkbox',{name})
  const valid=()=>dialog.locator('form').evaluate((form:HTMLFormElement)=>form.checkValidity())
  async function submit(){
    expect(await valid()).toBe(true)
    const next=requests.length+1
    await choose.click()
    await expect.poll(()=>requests.length).toBe(next)
    await expect(choose).toBeEnabled()
    expect(unexpected).toEqual([])
    return requests[next-1]
  }
  return {dialog,check,choose,submit,valid}
}

test('tracking keeps credentials, workspace paths and worker-specific settings out of the renderer request',async({page})=>{
  await page.setViewportSize({width:790,height:580})
  const {dialog,check,choose,submit,valid}=await openFactory(page)
  // The page behind has a button for it.
  await expect(dialog).not.toContainText('Open an existing pool')
  await check(/^Devin CLI/).check()
  expect(await valid()).toBe(false)
  await dialog.getByLabel('Devin plan').selectOption('devin-pro')
  await check(/^Claude Fable/).check()
  await expect(check(/^Claude Code/)).toBeChecked()
  await check(/^OpenAI credits/).check()
  await expect(choose).toBeInViewport()
  expect(await dialog.locator('.body').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(3)
  const tracking=await submit()
  expect(tracking.track.sort()).toEqual(['claude-cli','devin-pro','fable','openai'])
  expect(tracking).toMatchObject({allIn:false,connect:[],followModels:false,openaiModel:'',devinModel:''})
  expect(tracking).not.toHaveProperty('devinWorkspace')
  await check(/^Claude Code/).uncheck()
  await expect(check(/^Claude Fable/)).not.toBeChecked()
  await check(/^OpenAI credits/).uncheck()
  await check(/^Let these agents work/).check()
  await check(/^Follow new models/).check()
  const free=await submit()
  expect(free).toMatchObject({allIn:true,connect:['devin'],followModels:true,devinModel:''})
  await check(/^Use a metered/).check()
  await expect(check(/^Follow new models/)).toHaveCount(0)
  const uid=dialog.getByLabel('Devin model UID')
  expect(await valid()).toBe(false)
  await uid.fill('../untrusted')
  expect(await valid()).toBe(false)
  await uid.fill('glm-5.3')
  expect(await submit()).toMatchObject({devinModel:'glm-5.3',followModels:false})
  await check(/^Let these agents work/).uncheck()
  expect(await submit()).toMatchObject({connect:[],devinModel:'',followModels:false})
})

test('a combined factory maps exact model IDs to the right account and tracks Claude once',async({page})=>{
  const {dialog,check,submit,valid}=await openFactory(page)
  for(const name of [/^Codex /,/^Google Antigravity/,/^Claude Fable/,/^Devin CLI/,/^Grok /,/^GLM subscription/,/^OpenAI credits/,/^Anthropic credits/]){
    await check(name).first().check()
  }
  await dialog.getByLabel('Devin plan').selectOption('devin-max')
  await check(/^Codex also/).check()
  await check(/^Claude also/).check()
  await check(/^Let these agents work/).check()
  await check(/^Include Claude Opus/).check()
  await check(/^Follow new models/).check()
  expect(await valid()).toBe(false)
  await dialog.getByLabel('Included GLM model').fill('GLM-5.3')
  await dialog.getByLabel('OpenAI grant model').fill('claude-unrelated')
  await dialog.getByLabel('Anthropic grant model').fill('claude-example')
  expect(await valid()).toBe(false)
  await dialog.getByLabel('OpenAI grant model').fill('gpt-example')
  const combined=await submit()
  expect(combined.track.sort()).toEqual(['agy','anthropic','claude-cli-dual','codex-dual','devin-max-cli','fable','glm','grok-cli','openai'])
  expect(combined.connect.sort()).toEqual(['agy','anthropic','claude','codex','devin','fable','glm','grok','openai','opus'])
  expect(combined).toMatchObject({allIn:true,glmModel:'GLM-5.3',openaiModel:'gpt-example',anthropicModel:'claude-example',devinModel:'',followModels:true})
  expect(combined).not.toHaveProperty('devinWorkspace')
  await check(/^Let these agents work/).uncheck()
  expect(await submit()).toMatchObject({allIn:false,connect:[],glmModel:'',openaiModel:'',anthropicModel:'',followModels:false})
})
