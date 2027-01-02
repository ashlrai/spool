import { type Page } from '@playwright/test'
import { expect, test } from './app'
import type { Factory, Operation, Setup } from '../src/types'
import { demo } from './demo'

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
  expect(tracking).toMatchObject({allIn:false,connect:[],openaiModel:'',devinModel:''})
  expect(tracking).not.toHaveProperty('devinWorkspace')
  await check(/^Claude Code/).uncheck()
  await expect(check(/^Claude Fable/)).not.toBeChecked()
  await check(/^OpenAI credits/).uncheck()
  await check(/^Let these agents work/).check()
  const free=await submit()
  expect(free).toMatchObject({allIn:true,connect:['devin'],devinModel:''})
  await check(/^Use a metered/).check()
  const uid=dialog.getByLabel('Devin model UID')
  expect(await valid()).toBe(false)
  await uid.fill('../untrusted')
  expect(await valid()).toBe(false)
  await uid.fill('glm-5.3')
  expect(await submit()).toMatchObject({devinModel:'glm-5.3'})
  await check(/^Let these agents work/).uncheck()
  expect(await submit()).toMatchObject({connect:[],devinModel:''})
})

test('a combined factory maps exact model IDs to the right account and tracks Claude once',async({page})=>{
  const {dialog,check,submit,valid}=await openFactory(page)
  for(const name of [/^Codex /,/^Google Antigravity/,/^Claude Fable/,/^Devin CLI/,/^Grok /,/^GLM subscription/,/^OpenAI credits/,/^Anthropic credits/]){
    await check(name).first().check()
  }
  await dialog.getByLabel('Devin plan').selectOption('devin-max')
  // Which limits a plan has is for its first reading, not for a person to know.
  await expect(check(/has a limit/)).toHaveCount(0)
  await check(/^Let these agents work/).check()
  await check(/^Include Claude Opus/).check()
  expect(await valid()).toBe(false)
  await dialog.getByLabel('Included GLM model').fill('GLM-5.3')
  await dialog.getByLabel('OpenAI grant model').fill('claude-unrelated')
  await dialog.getByLabel('Anthropic grant model').fill('claude-example')
  expect(await valid()).toBe(false)
  await dialog.getByLabel('OpenAI grant model').fill('gpt-example')
  const combined=await submit()
  expect(combined.track.sort()).toEqual(['agy','anthropic','claude-cli','codex','devin-max-cli','fable','glm','grok-cli','openai'])
  expect(combined.connect.sort()).toEqual(['agy','anthropic','claude','codex','devin','fable','glm','grok','openai','opus'])
  expect(combined).toMatchObject({allIn:true,glmModel:'GLM-5.3',openaiModel:'gpt-example',anthropicModel:'claude-example',devinModel:''})
  expect(combined).not.toHaveProperty('devinWorkspace')
  await check(/^Let these agents work/).uncheck()
  expect(await submit()).toMatchObject({allIn:false,connect:[],glmModel:'',openaiModel:'',anthropicModel:''})
})

test('first launch distinguishes creating, opening and contributing; cancel leaves the welcome intact',async({page})=>{
  const calls:Operation[]=[]
  await page.setViewportSize({width:390,height:700})
  await page.exposeFunction('fixtureDispatch',({request}:{request:Operation})=>{
    calls.push(request)
    if(request.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(request.op==='outside')return {on:false,sessions:[]}
    return null // native pool-picker cancel, no write or sign-in
  })
  await page.addInitScript(()=>{
    const bridge=window as unknown as {fixtureDispatch:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return bridge.fixtureDispatch(frame)
    }}})
  })
  await page.goto('/')
  const choices=page.getByRole('group',{name:'Your factory'})
  const open=choices.getByRole('button',{name:'Open an existing factory'})
  await expect(choices.getByRole('button',{name:/Create a factory/})).toBeVisible()
  await expect(open).toHaveAccessibleDescription('Choose its pool.json file. You still review access before agents can work.')
  await expect(page.getByRole('button',{name:'Contribute to Spool'})).toBeVisible()
  await open.focus();await open.press('Enter')
  await expect.poll(()=>calls.filter(c=>c.op==='choose')).toEqual([{op:'choose'}])
  await expect(open).toBeEnabled()
  await expect(choices).toBeVisible()
  expect(calls.filter(c=>!['bootstrap','catalog','outside','choose'].includes(c.op))).toEqual([])
  expect(await choices.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThan(3)
  await page.getByRole('button',{name:'Contribute to Spool'}).click()
  await expect(page.getByText('← Back to Spool')).toBeVisible()
  expect(calls.filter(c=>c.op==='choose')).toHaveLength(1)
})

test('after Try offline the notice names Work, where Changes is a tab',async({page})=>{
  await demo(page,{
    bootstrap:null,
    practice:{name:'Practice',file:'/test/practice/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:false,autoRefresh:false}},
  })
  await page.getByRole('button',{name:'Try offline'}).click()
  const notice=page.getByRole('status').filter({hasText:'Practice case verified locally'})
  await expect(notice).toContainText('Open Work, then Changes, to inspect the result.')
  const rail=page.getByRole('navigation',{name:'Factory'})
  await expect(rail.getByRole('button',{name:'Changes'})).toHaveCount(0)
  await expect(rail.getByRole('button',{name:'Work'})).toBeVisible()
  await rail.getByRole('button',{name:'Work'}).click()
  await expect(page.getByRole('navigation',{name:'Work'}).getByRole('button',{name:'Changes'})).toBeVisible()
})

test('a dialog stays open when somebody marks its text and lets go beside it',async({page})=>{
  await openFactory(page)
  const dialog=page.getByRole('dialog'),name=dialog.getByLabel('New folder name')
  await name.fill('atlas-of-winter')
  const box=(await name.boundingBox())!
  await page.mouse.move(box.x+box.width/2,box.y+box.height/2);await page.mouse.down()
  await page.mouse.move(4,4,{steps:4});await page.mouse.up()
  await expect(name).toHaveValue('atlas-of-winter')
  await page.mouse.click(4,4)
  await expect(dialog).toHaveCount(0)
})

for(const kind of ['with reader setup','local only','tracking only'] as const)
test(`factory creation distinguishes configured workers from readiness: ${kind}`,async({page})=>{
  const local=kind==='local only',tracking=kind==='tracking only'
  const receipt:Setup={
    workspace:{name:'Fixture',file:'/test/factory/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:!local&&!tracking,autoRefresh:false}},
    enabled:tracking?[]:local?['ollama']:['claude'],tracking:!local,
    steps:local?[{id:'local-plan',why:'See whether your local model is ready',command:'synthetic local preview',contacts:['loopback']}]:[
      {id:'usage',why:'See how much each plan has left',command:'synthetic usage view',contacts:[]},
      {id:'install-claude',why:"Install what reads Claude's usage",command:'synthetic install step',contacts:['npm']},
      {id:'refresh',why:'Ask each one how much is left now',command:'synthetic usage refresh',contacts:['claude']},
      ...(tracking?[]:[{id:'forecast',why:'See who would get the first job',command:'synthetic forecast',contacts:[]}]),
    ],
  }
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await demo(page,{bootstrap:null,create:receipt})
  await page.getByRole('button',{name:/^Create a factory/}).click()
  const dialog=page.getByRole('dialog')
  if(local)await dialog.getByLabel('Model ID').fill('fixture-model')
  else{
    await dialog.getByRole('checkbox',{name:/^Claude Code/}).check()
    if(!tracking)await dialog.getByRole('checkbox',{name:/^Let these agents work/}).check()
  }
  await dialog.getByRole('button',{name:'Choose location'}).click()
  const setup=page.getByRole('dialog',{name:'Factory created'})
  await expect(setup).toBeVisible()
  await expect(setup).toContainText('/test/factory/pool.json')
  await expect(setup).not.toContainText('Your factory is ready')
  if(tracking){
    await expect(setup).toContainText('No agent may work yet')
    await expect(setup.getByRole('button',{name:'View usage'})).toBeVisible()
    await expect(setup.getByRole('button',{name:'Preview first job'})).toHaveCount(0)
    await expect(setup).not.toContainText('Configured agents')
  }else{
    await expect(setup).toContainText('Configured agents')
    await expect(setup).toContainText('This setup has not confirmed that they can run yet.')
    await expect(setup.getByRole('button',{name:'Preview first job'})).toBeVisible()
  }
  await expect(setup.getByRole('button',{name:'Open fleet'})).toBeVisible()
  await expect(setup.getByRole('button',{name:'Copy step'})).toHaveCount(local?0:1)
  if(!local)await expect(setup).toContainText('synthetic install step')
  await expect(setup).not.toContainText('synthetic local preview')
  await expect(setup).not.toContainText('synthetic usage refresh')
  expect(errors).toEqual([])
})
