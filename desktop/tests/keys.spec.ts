import { mkdirSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from 'node:fs'
import { join, relative } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { known } from '../src/vault'
import { visit } from './app'
import { createFleet, engine, nativeBridge, test } from './native'

// All keys and names here are made up. The vault is in the test's own folder,
// because native.ts names that place, and a debug engine has no keychain.
const VALUE='made-up-value-0123456789'
type Native=ReturnType<typeof nativeBridge>
const beside=({root}:Native,...path:string[])=>join(root,'..',...path)
const home=(native:Native,...path:string[])=>beside(native,'config','spool',...path)
const section=(page:Page)=>page.getByRole('region',{name:'Keys and accounts'})
const adding=(page:Page)=>section(page).getByRole('button',{name:'Add a key or an account'})
const row=(page:Page,name:string)=>page.locator('.rsRow',{has:page.getByRole('button',{name,exact:true})})
const sheet=(page:Page,name?:string)=>page.getByRole('dialog',{name,exact:true})
const field=(page:Page)=>sheet(page).getByLabel('Key',{exact:true})
const files=(dir:string):string[]=>readdirSync(dir,{withFileTypes:true}).flatMap(f=>f.isDirectory()?files(join(dir,f.name)):[join(dir,f.name)])
async function shot(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(root){mkdirSync(root,{recursive:true});await page.screenshot({path:join(root,name+'.png'),animations:'disabled'})}
}
async function open(page:Page,native:Native){
  createFleet(native.root)
  await native.trust(false)
  await native.load(page)
  await visit(page,'Everything')
  await expect(section(page)).toBeVisible()
}
/** What somebody does who was in a terminal and comes back. */
const back=(page:Page)=>page.evaluate(()=>window.dispatchEvent(new Event('focus')))

/** All that the page still holds in memory, with what React and its fields keep. */
async function memory(page:Page){
  const client=await page.context().newCDPSession(page),parts:string[]=[]
  client.on('HeapProfiler.addHeapSnapshotChunk',({chunk})=>parts.push(chunk))
  await client.send('HeapProfiler.collectGarbage')
  await client.send('HeapProfiler.takeHeapSnapshot',{reportProgress:false})
  await client.detach()
  return parts.join('')
}

test('a key goes from its field to the engine once and stays nowhere else',async({page,native,browserName})=>{
  const own=beside(native,'engine'),log=beside(native,'started')
  writeFileSync(own,`#!/bin/sh\nprintf '%s\\n' "$*" >>"${log}"\nexec "${engine}" "$@"\n`,{mode:0o700})
  const desk=nativeBridge(native.root,{SPOOL_TEST_ENGINE:own}),said:string[]=[]
  page.on('console',m=>said.push(m.text()))
  try{
    await open(page,desk)
    // What the bridge answers, also when it refuses.
    await page.evaluate(()=>{
      const inner=(window as unknown as {__TAURI_INTERNALS__:{invoke:(...args:unknown[])=>Promise<unknown>}}).__TAURI_INTERNALS__,ask=inner.invoke
      const heard:string[]=[];Object.assign(window,{heard})
      inner.invoke=(...args)=>ask(...args).then(reply=>{heard.push(JSON.stringify(reply));return reply},error=>{heard.push(String(error));throw error})
    })
    const shown=()=>page.evaluate(()=>JSON.stringify([document.documentElement.outerHTML,{...localStorage},{...sessionStorage},location.href,
      [...document.querySelectorAll('input,textarea')].map(x=>(x as HTMLInputElement).value),(window as unknown as {heard:string[]}).heard]))
    // Only Chromium lets a test read its memory.
    const held=async()=>browserName==='chromium'?(await memory(page)).includes(VALUE):undefined
    const nowhere=async()=>{
      expect(await shown()).not.toContain(VALUE)
      await expect.poll(held).not.toBe(true)
      expect(said.join()+readFileSync(log,'utf8')).not.toContain(VALUE)
    }
    await adding(page).click()
    await sheet(page).getByLabel('Name').fill('acme_api_key')
    await sheet(page).getByLabel('Where it may go').fill('api..acme.dev')
    await field(page).focus()
    await page.keyboard.insertText(VALUE)
    // The search finds it where it is while somebody types it.
    expect(await shown()).toContain(VALUE)
    expect(await held()).not.toBe(false)
    await sheet(page).getByRole('button',{name:'Add key'}).click()
    await expect(sheet(page).getByRole('alert')).toHaveText('expected one host, such as api.example.com')
    await expect(field(page)).toHaveValue('')
    await expect(field(page)).toBeFocused()
    await expect(field(page)).toHaveAttribute('placeholder','Paste the key again')
    await page.keyboard.press('ControlOrMeta+z')
    await expect(field(page)).toHaveValue('')
    await nowhere()
    // WebKit took back the edit before it instead, in another field.
    await sheet(page).getByLabel('Name').fill('acme_api_key')
    await sheet(page).getByLabel('Where it may go').fill('api.acme.dev')
    await field(page).focus()
    await page.keyboard.insertText(' '+VALUE+' ')
    await page.keyboard.press('Enter')
    await expect(row(page,'ACME_API_KEY')).toContainText('api.acme.dev')
    await nowhere()
    expect(readFileSync(log,'utf8').match(/vault set .*/g)).toEqual(['vault set --for=api..acme.dev -- ACME_API_KEY','vault set --for=api.acme.dev -- ACME_API_KEY'])
    const holding=files(beside(native)).filter(file=>readFileSync(file,'utf8').includes(VALUE))
    expect(holding.map(file=>relative(home(native),file))).toEqual([join('vault','ACME_API_KEY')])
    expect(readFileSync(holding[0],'utf8')).toBe(JSON.stringify(VALUE))
    // What somebody typed and did not send goes with the dialog.
    await row(page,'ACME_API_KEY').locator('.rsName').click()
    await field(page).focus()
    await page.keyboard.insertText(VALUE+'-2')
    await sheet(page).getByRole('button',{name:'Cancel'}).click()
    await nowhere()
  }finally{await desk.close()}
})

test('a key is added with the keyboard alone',async({page,native})=>{
  await open(page,native)
  await expect(section(page)).toContainText('agents can use it without ever seeing it')
  await expect(section(page).getByRole('button')).toHaveCount(1)
  await adding(page).focus()
  await page.keyboard.press('Enter')
  const add=sheet(page,'Add a key or an account'),name=add.getByRole('combobox',{name:'Name'})
  await expect(name).toBeFocused()
  // What cannot be right is said before the key leaves its field.
  await page.keyboard.type('acme key')
  await page.keyboard.press('Enter')
  await expect(name).toBeFocused()
  await page.keyboard.press('ControlOrMeta+a')
  await page.keyboard.type('acme_api_key')
  await page.keyboard.press('Tab')
  await expect(field(page)).toBeFocused()
  // What password managers and spelling checks go by.
  for(const [name,value] of Object.entries({type:'password',autocomplete:'off',autocorrect:'off',autocapitalize:'none',spellcheck:'false','data-1p-ignore':'true','data-bwignore':'true','data-lpignore':'true'}))
    await expect(field(page)).toHaveAttribute(name,value)
  await page.keyboard.type('short')
  await page.keyboard.press('Enter')
  await expect(field(page)).toBeFocused()
  await page.keyboard.press('ControlOrMeta+a')
  await page.keyboard.type(VALUE)
  await page.keyboard.press('Tab')
  await expect(add.getByRole('textbox',{name:'Where it may go'})).toBeFocused()
  await page.keyboard.type('acme')
  await page.keyboard.press('Enter')
  await expect(add.getByRole('alert')).toHaveText('Write each host in full, such as api.example.com.')
  await expect(field(page)).toHaveValue(VALUE)
  await page.keyboard.press('ControlOrMeta+a')
  await page.keyboard.type('https://api.acme.dev/v1')
  await page.keyboard.press('Enter')
  await expect(row(page,'ACME_API_KEY')).toContainText('api.acme.dev')
  await expect(page.getByText('ACME_API_KEY is added.')).toBeVisible()
  await expect(adding(page)).toBeFocused()
})

test('a key of several lines is refused instead of cut',async({page,native})=>{
  await open(page,native)
  await adding(page).click()
  const paste=(text:string)=>field(page).evaluate((el,text)=>{
    const data=new DataTransfer();data.setData('text',text)
    return el.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  },text)
  expect(await paste(VALUE+'\n')).toBe(true)
  await expect(sheet(page).getByRole('alert')).toHaveCount(0)
  expect(await paste('-----BEGIN-----\r\n'+VALUE)).toBe(false)
  await expect(sheet(page).getByRole('alert')).toContainText('spool vault set NAME --open < FILE')
})

test('a kept key gets a new value, and the form knows what it may do',async({page,native})=>{
  native.input(VALUE,'vault','set','OPENAI_API_KEY','--for','api.openai.com','--for','eu.api.openai.com')
  native.cli('account','add','work','--owner','acme')
  await open(page,native)
  await expect(row(page,'OPENAI_API_KEY')).toContainText('Lent as a stand-in')
  await expect(row(page,'OPENAI_API_KEY')).toContainText('In a private file')
  await expect(row(page,'OPENAI_API_KEY')).toContainText('No use recorded')
  await expect(row(page,'OPENAI_API_KEY').locator('[data-brand=openai]')).toBeVisible()
  writeFileSync(home(native,'vault','OPENAI_API_KEY-used'),'')
  await back(page)
  await expect(row(page,'OPENAI_API_KEY')).toContainText(/Used (just now|\d+s ago)/)
  await row(page,'OPENAI_API_KEY').locator('.rsName').click()
  await expect(field(page)).toBeFocused()
  await expect(sheet(page,'OPENAI_API_KEY').getByLabel('Where it may go')).toHaveValue('api.openai.com, eu.api.openai.com')
  await field(page).fill(VALUE+'-2')
  await sheet(page).getByRole('button',{name:'Replace key'}).click()
  await expect(page.getByText('OPENAI_API_KEY is replaced.')).toBeVisible()
  expect(readFileSync(home(native,'vault','OPENAI_API_KEY'),'utf8')).toBe(JSON.stringify(VALUE+'-2'))
  await expect(row(page,'OPENAI_API_KEY')).toContainText('api.openai.com, eu.api.openai.com')
  // A known name brings its host along, and one that is kept already says so.
  await adding(page).click()
  await sheet(page).getByLabel('Name').fill('gh_token')
  await expect(sheet(page).getByLabel('Where it may go')).toHaveValue('api.github.com')
  await sheet(page).getByLabel('Name').fill('OPENAI_API_KEY')
  await expect(sheet(page).getByLabel('Where it may go')).toHaveValue('api.openai.com, eu.api.openai.com')
  await expect(sheet(page)).toContainText('OPENAI_API_KEY is kept already. The new key takes its place.')
  await sheet(page).getByLabel('Name').fill('gh_token')
  await sheet(page).getByLabel('Account').selectOption('work')
  await sheet(page).getByRole('checkbox',{name:/^Hand it over as it is/}).check()
  await expect(sheet(page).getByLabel('Where it may go')).toHaveCount(0)
  await field(page).fill(VALUE)
  await sheet(page).getByRole('button',{name:'Add key'}).click()
  await expect(row(page,'work/GH_TOKEN')).toContainText('Any host')
  await expect(row(page,'work/GH_TOKEN')).toContainText('Handed over as it is')
  await expect(row(page,'work')).toContainText('1 key of its own')
  await expect(row(page,'work')).toContainText('No sign-in')
  // Its owner can be on GitHub or GitLab, so it has the mark of neither.
  await expect(row(page,'work').locator('[data-brand]')).toHaveCount(0)
})

test('a .env file is imported, and the keys nobody knows get a host',async({page,native})=>{
  const env=beside(native,'.env')
  writeFileSync(env,`PORT=80\nOPENAI_API_KEY=${VALUE}\nGROQ_API_KEY=${VALUE}-2\nACME_API_KEY=${VALUE}-3\nACME_TOKEN=${VALUE}-4\n`)
  native.input('another-made-up-value','vault','set','GROQ_API_KEY')
  const desk=nativeBridge(native.root,{SPOOL_TEST_FILE:env})
  try{
    await open(page,desk)
    await adding(page).click()
    await sheet(page).getByRole('button',{name:'.env file'}).click()
    await sheet(page).getByRole('checkbox',{name:/^Take the kept keys out of the file/}).check()
    await sheet(page).getByRole('button',{name:'Choose a file'}).click()
    await expect(sheet(page)).toContainText('KeptOPENAI_API_KEY. Taken out of the file.')
    await expect(sheet(page)).toContainText('Not keptGROQ_API_KEY. Another value is kept under this name.')
    expect(await page.content()).not.toContain('made-up')
    expect(readFileSync(env,'utf8')).toBe(`PORT=80\nOPENAI_API_KEY=kept-in-spool-vault\nGROQ_API_KEY=${VALUE}-2\nACME_API_KEY=${VALUE}-3\nACME_TOKEN=${VALUE}-4\n`)
    await sheet(page).getByRole('button',{name:'Add ACME_API_KEY'}).click()
    await expect(sheet(page).getByLabel('Name')).toHaveValue('ACME_API_KEY')
    await field(page).fill(VALUE+'-3')
    await sheet(page).getByLabel('Where it may go').fill('api.acme.dev')
    await sheet(page).getByRole('button',{name:'Add key'}).click()
    await expect(sheet(page)).toContainText('KeptOPENAI_API_KEY. Taken out of the file.AddedACME_API_KEY. Still in the file.')
    await expect(sheet(page).getByRole('button',{name:/^Add /})).toHaveText(['Add ACME_TOKEN'])
    await sheet(page).getByRole('button',{name:'Done'}).click()
    await expect(section(page).locator('.rsName')).toHaveText(['ACME_API_KEY','GROQ_API_KEY','OPENAI_API_KEY'])
  }finally{await desk.close()}
})

test('a key is forgotten only after a confirmation that names it',async({page,native})=>{
  native.input(VALUE,'vault','set','OPENAI_API_KEY')
  await open(page,native)
  const ask=sheet(page,'Forget OPENAI_API_KEY?')
  await row(page,'OPENAI_API_KEY').getByRole('button',{name:'Forget OPENAI_API_KEY'}).click()
  await expect(ask).toContainText('At its service the key works until you revoke it there.')
  await expect(ask.getByRole('button',{name:'Cancel'})).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(ask).toHaveCount(0)
  expect(readdirSync(home(native,'vault'))).toEqual(['OPENAI_API_KEY'])
  await row(page,'OPENAI_API_KEY').locator('.rsName').click()
  await sheet(page).getByRole('button',{name:'Forget key'}).click()
  await ask.getByRole('button',{name:'Forget key'}).click()
  await expect(page.getByText('OPENAI_API_KEY is forgotten.')).toBeVisible()
  await expect(section(page)).toContainText('Keep a key here')
  expect(readdirSync(home(native,'vault'))).toEqual([])
})

test('an account is added, signed in to, changed and removed',async({page,native})=>{
  const key=beside(native,'id_work'),desk=nativeBridge(native.root,{SPOOL_TEST_FILE:key})
  writeFileSync(key,'')
  try{
    await open(page,desk)
    await adding(page).click()
    await sheet(page).getByRole('button',{name:'Account',exact:true}).click()
    await sheet(page).getByLabel('Name').fill('work')
    await sheet(page).getByLabel('Owners of its repositories').fill('acme, gitlab.com/acme')
    await sheet(page).getByLabel('Email for its commits').fill('you@acme.dev')
    await sheet(page).getByLabel('SSH key for Git').selectOption('Choose a file when I save')
    await sheet(page).getByRole('button',{name:'Add account'}).click()
    await expect(sheet(page,'work')).toContainText('Nobody has signed in yet.')
    await expect(sheet(page,'work')).toContainText('spool as work -- gh auth login')
    await page.keyboard.press('Escape')
    const work=row(page,'work'),state=work.locator('.rsState')
    for(const text of ['acme, gitlab.com/acme','Commits as you@acme.dev','SSH key id_work','No sign-in'])await expect(work).toContainText(text)
    await expect(work.locator('[data-brand=gitlab]')).toBeVisible()
    mkdirSync(home(native,'accounts','work','gh'),{recursive:true})
    writeFileSync(home(native,'accounts','work','gh','hosts.yml'),'github.com:\n    user: you\n')
    await back(page)
    await expect(state).toHaveText('Signed inGitHub')
    await expect(work.locator('[data-brand=github]')).toBeVisible()
    // Without its own key, Git would offer another one. So nothing runs.
    rmSync(key)
    await back(page)
    await expect(state).toContainText('SSH key is missing')
    await work.locator('.rsName').click()
    await expect(sheet(page)).toContainText('No program can act as this account.')
    await sheet(page).getByLabel('SSH key for Git').selectOption('The ones Git uses now')
    await sheet(page).getByLabel('Email for its commits').fill('')
    await sheet(page).getByRole('button',{name:'Save changes'}).click()
    await expect(page.getByText('work is saved.')).toBeVisible()
    await expect(state).toHaveText('Signed inGitHub')
    await expect(work).not.toContainText('Commits as')
    await expect(work).not.toContainText('SSH key')
    // The same name again would change this account without a word.
    await adding(page).click()
    await sheet(page).getByRole('button',{name:'Account',exact:true}).click()
    await sheet(page).getByLabel('Name').fill('work')
    await sheet(page).getByLabel('Owners of its repositories').fill('other')
    await sheet(page).getByRole('button',{name:'Add account'}).click()
    await expect(sheet(page).getByRole('alert')).toHaveText('There is an account called work already. Open it to change it.')
    await sheet(page).getByRole('button',{name:'Cancel'}).click()
    await work.getByRole('button',{name:'Remove work'}).click()
    await expect(sheet(page,'Remove work?')).toContainText('spool as work -- gh auth logout')
    await sheet(page).getByRole('button',{name:'Remove account'}).click()
    await expect(page.getByText('work is removed.')).toBeVisible()
    await expect(work).toHaveCount(0)
    expect(readdirSync(home(native,'accounts'))).toEqual([])
  }finally{await desk.close()}
})

test('an account stays as it is until somebody chooses its SSH key',async({page,native})=>{
  native.cli('account','add','work','--owner','acme')
  await open(page,native)
  await row(page,'work').locator('.rsName').click()
  await sheet(page).getByLabel('Owners of its repositories').fill('other')
  await sheet(page).getByLabel('SSH key for Git').selectOption('Choose a file when I save')
  // This bridge has no window for files, which is like closing it.
  const save=sheet(page).getByRole('button',{name:'Save changes'})
  await save.click()
  await expect(save).toBeEnabled()
  await sheet(page).getByRole('button',{name:'Close',exact:true}).last().click()
  await expect(row(page,'work')).toContainText('acme')
})

test('a pool that nobody reviewed shows no keys',async({page,native})=>{
  native.input(VALUE,'vault','set','OPENAI_API_KEY')
  createFleet(native.root)
  await native.load(page)
  await visit(page,'Everything')
  await expect(page.getByRole('button',{name:'Review this pool to see the tools, keys and agents on its computers.'})).toBeVisible()
  await expect(row(page,'This computer')).toBeVisible()
  await expect(section(page)).toHaveCount(0)
  // It did not ask either. The bridge would have refused with an error.
  await expect(page.getByRole('alert')).toHaveCount(0)
})

test('a vault that cannot be read is not shown as an empty one',async({page,native})=>{
  createFleet(native.root)
  await native.trust(false)
  mkdirSync(home(native),{recursive:true})
  writeFileSync(home(native,'vault.json'),'{"version":2,"keys":{}}')
  await native.load(page)
  await visit(page,'Everything')
  await expect(page.getByRole('alert')).toHaveText('a newer Spool made this vault. Update Spool to use it')
  await expect(section(page)).toHaveCount(0)
  rmSync(home(native,'vault.json'))
  // The rest of a check would look for tools on the computer that runs this.
  await page.evaluate(()=>{
    const inner=(window as unknown as {__TAURI_INTERNALS__:{invoke:(...args:unknown[])=>Promise<unknown>}}).__TAURI_INTERNALS__,ask=inner.invoke
    inner.invoke=(...args)=>JSON.stringify(args).includes('"refresh":true')?new Promise(()=>{}):ask(...args)
  })
  await page.getByRole('button',{name:'Check now'}).click()
  await expect(section(page)).toBeVisible()
  await expect(page.getByRole('alert')).toHaveCount(0)
})

test('the form knows the same services as the engine',()=>{
  const table=readFileSync(join('..','src','vault.rs'),'utf8').matchAll(/^ {4}\("([A-Z_]+)", "([a-z.]+)", (?:None|Some)/gm)
  expect(known).toEqual(Object.fromEntries([...table].map(([,name,host])=>[name,host])))
})

/** Keys and accounts as somebody has them after some weeks. */
function furnish(native:Native){
  for(const how of [['ACME_API_KEY','--for','api.acme.dev'],['ANTHROPIC_API_KEY'],['OPENAI_API_KEY'],['STRIPE_SECRET_KEY'],['work/GH_TOKEN','--open']])native.input(VALUE,'vault','set',...how)
  native.cli('account','add','club','--owner','gitlab.com/tinkerers')
  native.cli('account','add','work','--owner','acme,acme-labs','--email','you@acme.dev')
  for(const [dir,file,text] of [['gh','hosts.yml','user: you'],['aws','config','login_session = you']]){
    mkdirSync(home(native,'accounts','work',dir),{recursive:true})
    writeFileSync(home(native,'accounts','work',dir,file),text)
  }
  const now=Math.floor(Date.now()/1000),list=home(native,'vault.json'),vault=JSON.parse(readFileSync(list,'utf8'))
  Object.values(vault.keys as {since:number}[]).forEach((key,i)=>{key.since=now-86400*[12,64,64,41,33][i]})
  writeFileSync(list,JSON.stringify(vault))
  for(const [name,ago] of [['ANTHROPIC_API_KEY',240],['OPENAI_API_KEY',7900],['work.GH_TOKEN',190000]] as const){
    const mark=home(native,'vault',name+'-used')
    writeFileSync(mark,'');utimesSync(mark,now-ago,now-ago)
  }
}

test('the search finds keys and accounts too',async({page,native})=>{
  furnish(native)
  await open(page,native)
  const search=page.getByRole('searchbox',{name:'Filter accounts'}),names=section(page).locator('.rsName')
  await expect(names).toHaveText(['ACME_API_KEY','ANTHROPIC_API_KEY','OPENAI_API_KEY','STRIPE_SECRET_KEY','work/GH_TOKEN','club','work'])
  await search.fill('acme')
  await expect(names).toHaveText(['ACME_API_KEY','work'])
  await expect(page.getByText('Nothing matches')).toHaveCount(0)
  await search.fill('stripe.com')
  await expect(names).toHaveText(['STRIPE_SECRET_KEY'])
  await search.fill('nothing-like-it')
  await expect(section(page)).toHaveCount(0)
  await expect(page.getByText('Nothing matches')).toBeVisible()
  await search.fill('')
  await page.getByRole('group',{name:'Kind'}).getByRole('button',{name:/^CLI/}).click()
  await expect(section(page)).toHaveCount(0)
})

test('the section fits light and dark, narrow and wide',async({page,native})=>{
  await open(page,native)
  await page.getByRole('button',{name:'Close leader'}).click()
  const theme=(name:string)=>page.evaluate(name=>{document.documentElement.dataset.theme=name},name)
  const look=async(name:string)=>{
    for(const [width,height] of [[1280,1040],[820,1040],[390,844]]){
      await page.setViewportSize({width,height})
      for(const shade of ['light','dark']){
        await theme(shade)
        await section(page).evaluate(el=>el.scrollIntoView({block:'center'}))
        const cut=await section(page).evaluate(el=>[...el.querySelectorAll('*')].filter(e=>e.getBoundingClientRect().right>el.getBoundingClientRect().right+1).length)
        expect(cut,name+' at '+width+' in '+shade).toBe(0)
        await shot(page,`keys-${name}-${width}-${shade}`)
      }
    }
    await page.setViewportSize({width:1440,height:930})
  }
  await look('empty')
  furnish(native)
  await back(page)
  await expect(row(page,'work')).toContainText('GitHub, AWS')
  await expect(row(page,'club')).toContainText('Needs sign-in')
  await look('filled')
  await page.getByRole('button',{name:'Show as a grid'}).click()
  await expect(section(page).locator('xpath=ancestor-or-self::*[contains(@class,"rsGrid")]')).toHaveCount(1)
  await look('grid')
})
