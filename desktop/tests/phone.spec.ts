import { devices, expect, type Browser, type Page } from '@playwright/test'
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { once } from 'node:events'
import { createInterface } from 'node:readline'
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { createServer, type AddressInfo } from 'node:net'
import { soon } from './app'
import { createFleet, engine, nativeBridge, test } from './native'

// The page a phone loads is served by the engine itself, so these run against
// the real server with no desktop app involved.
const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()

async function serve(root:string,...flags:string[]){
  const child:ChildProcess=spawn(engine,['remote','serve','--port','0','--attached',...flags],{cwd:root,stdio:['pipe','pipe','inherit']})
  const line=await new Promise<string>((ok,no)=>{createInterface({input:child.stdout!}).once('line',ok);child.once('exit',()=>no(Error('server ended')))})
  return {address:JSON.parse(line).address as string,async stop(){const gone=new Promise(r=>child.once('exit',r));child.stdin!.end();await gone}}
}
async function phone(browser:Browser,scheme:'light'|'dark'='light'){
  const {defaultBrowserType:_,...iphone}=devices['iPhone 15']
  const context=await browser.newContext({...iphone,colorScheme:scheme,reducedMotion:'reduce'})
  const page=await context.newPage()
  await page.clock.install()
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(String(e)))
  page.on('console',m=>{if(m.type()==='error'&&!/40[139]/.test(m.text()))errors.push(m.text())})
  return {page,async close(){await context.close();expect(errors).toEqual([])}}
}
// The desktop uses the default port. Here every test gets a free one, so none
// has to wait for another.
async function desktop(page:Page,root:string,extra:Record<string,string>){
  for(const verb of ['serve','pair','connect'])
    expect(execFileSync(engine,['remote',verb,'--help'],{encoding:'utf8'})).toContain('[default: 8470]')
  const free=createServer().listen(0,'127.0.0.1')
  await once(free,'listening')
  const {port}=free.address() as AddressInfo
  await new Promise(done=>free.close(done))
  const own=join(root,'..','spool')
  writeFileSync(own,`#!/bin/sh
case "$*" in *"remote serve"*|*"remote pair"*|*"remote connect"*) set -- "$@" --port ${port};; esac
exec "${engine}" "$@"
`,{mode:0o700})
  await page.clock.install()
  return {address:'http://127.0.0.1:'+port,desk:nativeBridge(root,{...extra,SPOOL_TEST_ENGINE:own})}
}
const code=(native:{cli:(...args:string[])=>{link:string;code:string}})=>native.cli('remote','pair','--url','https://phone.example.test')

test('a phone pairs from a link, steers a running job and stops the shift',async({browser,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  native.cli('status','--refresh','--all-in')
  writeFileSync(join(native.root,'hold'),'')
  const server=await serve(native.root,'--start','--live','--leader','local')
  const {page,close}=await phone(browser)
  const {link}=code(native)
  await page.goto(server.address+'/'+new URL(link).hash)
  // The one-time code must not stay in the address bar or the history.
  await expect.poll(()=>page.url()).toBe(server.address+'/')
  await shot(page,'phone-pair')
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
  await expect(page.locator('main')).toContainText('1 waiting')

  await page.getByRole('button',{name:'Start work'}).click()
  await shot(page,'phone-start')
  await page.getByRole('button',{name:'Until the queue is empty'}).click()
  await soon(page,expect=>expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible())
  await expect(page.getByLabel('Working now')).toContainText('first-job')
  await shot(page,'phone-working')
  await page.getByRole('button',{name:'Steer'}).click()
  const sheet=page.getByRole('dialog',{name:'first-job'})
  await expect(sheet).toContainText('Replace the placeholder value')
  await expect(sheet).toContainText('1 file in scope')
  const box=sheet.getByLabel('Note to this job’s agents')
  await box.fill('Keep the <b>newline</b>.')
  await sheet.getByRole('button',{name:'Send note'}).click()
  // Shown as typed. Nothing a person or an agent writes is ever markup.
  await expect(sheet.locator('.notes li')).toContainText('Keep the <b>newline</b>.')
  await expect(box).toHaveValue('')
  await shot(page,'phone-note')
  await sheet.getByRole('button',{name:'Close'}).click()

  await page.getByRole('button',{name:'Stop'}).click()
  rmSync(join(native.root,'hold'))
  await soon(page,expect=>expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible())
  await page.getByRole('button',{name:'Jobs',exact:true}).click()
  await expect(page.locator('main')).toContainText('first-job')

  await page.getByRole('button',{name:'Usage',exact:true}).click()
  await expect(page.locator('.spools li')).toHaveCount(4)
  await expect(page.locator('.spools')).toContainText('28%')
  await shot(page,'phone-usage')

  await page.getByRole('button',{name:'Leader',exact:true}).click()
  await page.getByLabel('Message the leader').fill('What should run next?')
  await page.getByRole('button',{name:'Send',exact:true}).click()
  await expect(page.locator('.mine')).toHaveText('What should run next?')
  await soon(page,expect=>expect(page.locator('.reply')).toContainText('The local worker can take the next job.'))
  await shot(page,'phone-leader')
  expect(readFileSync(join(native.root,'goals'),'utf8')).toContain('answer request.json')
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)

  // Opening the page again needs no new code, until the phone is removed.
  await page.reload()
  await expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
  native.cli('remote','revoke','--all')
  await soon(page,expect=>expect(page.getByRole('heading',{name:'Pair with Spool'})).toBeVisible())
  await expect(page.getByRole('alert')).toContainText('no longer paired')
  await close();await server.stop()
})

test('a phone without permission to start work says so, and survives a lost server',async({browser,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  const server=await serve(native.root)
  const {page}=await phone(browser,'dark')
  await page.goto(server.address)
  await page.getByLabel('Code').fill('2222-2222')
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await expect(page.getByRole('alert')).toContainText('wrong or no longer valid')
  await page.getByLabel('Code').fill(code(native).code.toLowerCase())
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await expect(page.locator('main')).toContainText('Start work from your computer.')
  await expect(page.getByRole('button',{name:'Leader',exact:true})).toHaveCount(0)
  await page.getByRole('button',{name:'Jobs',exact:true}).click()
  await page.getByRole('button',{name:/first-job/}).click()
  await page.getByRole('button',{name:'Cancel job'}).click()
  await page.getByRole('button',{name:'Tap again to cancel this job'}).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect(page.locator('main')).toContainText('Finished')
  await shot(page,'phone-dark')
  await server.stop()
  await soon(page,expect=>expect(page.locator('header')).toContainText('Offline'))
  await expect(page.locator('main')).toContainText('first-job')
  expect(existsSync(join(native.root,'goals'))).toBe(false)
  await page.context().close()
})

test('the desktop turns phone access on, connects it, pairs a phone and turns it off',async({page,browser,native})=>{
  test.skip(process.platform==='win32','The stand-in for Tailscale is a shell script')
  createFleet(native.root)
  // Never the real Tailscale: this one keeps its config in a file.
  const tools=join(native.root,'..','tools')
  mkdirSync(tools)
  const {address,desk}=await desktop(page,native.root,{PATH:tools+':'+process.env.PATH})
  const web=JSON.stringify({Web:{'studio.tail1.ts.net:443':{Handlers:{'/':{Proxy:address}}}}})
  writeFileSync(join(tools,'tailscale'),`#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
  "status --json") echo '{"Self":{"DNSName":"studio.tail1.ts.net."}}';;
  "serve status --json") cat serve.json 2>/dev/null || echo '{}';;
  *) echo "$*" >> asked
     if [ ! -e approved ]; then touch approved; echo '    https://login.tailscale.com/f/serve?node=n1'; exec sleep 30; fi
     echo '${web}' > serve.json;;
esac
`,{mode:0o700})
  try{
    await desk.trust(true)
    await desk.load(page)
    await page.getByRole('button',{name:'Phone',exact:true}).click()
    const sheet=page.getByRole('dialog',{name:'Phone access'})
    await expect(sheet).toContainText('It is never public')
    await expect(sheet.getByRole('checkbox',{name:/Start work/})).toBeChecked()
    await expect(sheet.getByRole('checkbox',{name:/Message the leader/})).toBeChecked()
    await shot(page,'desk-phone-off')
    await sheet.getByRole('button',{name:'Turn on'}).click()
    await expect(sheet.getByRole('heading',{name:'Connect to your private network'})).toBeVisible({timeout:15_000})
    // Nothing touches the operator's network until they ask for it.
    expect(existsSync(join(tools,'asked'))).toBe(false)
    await shot(page,'desk-phone-connect')
    await sheet.getByRole('button',{name:'Connect',exact:true}).click()
    await expect(sheet).toContainText('https://login.tailscale.com/f/serve?node=n1')
    await shot(page,'desk-phone-approve')
    await sheet.getByRole('button',{name:'Connect again'}).click()
    await expect(sheet.getByRole('heading',{name:'Scan with your phone’s camera'})).toBeVisible()
    await expect(sheet.getByRole('img',{name:/QR code/})).toBeVisible()
    await shot(page,'desk-phone-scan')
    const typed=await sheet.getByLabel('Pairing code').textContent()

    const mobile=await phone(browser)
    await mobile.page.goto(address)
    await mobile.page.getByLabel('Code').fill(typed!)
    await mobile.page.getByLabel('Name for this phone').fill('My phone')
    await mobile.page.getByRole('button',{name:'Pair this phone'}).click()
    await expect(mobile.page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
    await soon(page,expect=>expect(sheet.getByRole('heading',{name:'My phone is paired'})).toBeVisible())
    await shot(page,'desk-phone-paired')

    // A permission changed here holds on the phone at once, with no new code.
    await expect(mobile.page.getByRole('button',{name:'Leader',exact:true})).toBeVisible()
    await sheet.getByRole('checkbox',{name:/Message the leader/}).click()
    await expect(sheet.getByRole('checkbox',{name:/Message the leader/})).not.toBeChecked()
    await soon(mobile.page,expect=>expect(mobile.page.getByRole('button',{name:'Leader',exact:true})).toHaveCount(0))
    await sheet.getByRole('button',{name:'Remove My phone'}).click()
    await expect(sheet.getByRole('region',{name:'Paired phones'})).toHaveCount(0)
    await soon(mobile.page,expect=>expect(mobile.page.getByRole('heading',{name:'Pair with Spool'})).toBeVisible())

    await sheet.getByRole('button',{name:'Turn off'}).click()
    await expect(sheet.getByRole('button',{name:'Turn on'})).toBeVisible()
    await expect.poll(()=>fetch(address).then(()=>'up',()=>'down')).toBe('down')
    await mobile.page.context().close()
  }finally{await desk.close()}
})

test('a chat app is connected, linked with one code and disconnected',async({page,native})=>{
  test.skip(process.platform==='win32','The stand-in for the chat adapter is a shell script')
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  // Runs in place of the adapter's Python, so nothing here can reach a service.
  const home=join(native.root,'..','home'),bin=join(home,'.local','bin')
  mkdirSync(bin,{recursive:true})
  writeFileSync(join(home,'chat.py'),`
import json, os, sys, threading, time
from pathlib import Path
sys.stdin.read(int(sys.stdin.readline()))
setup, home = json.loads(sys.stdin.readline()), Path(${JSON.stringify(home)})
def say(**row): print(json.dumps(row), flush=True)
if setup["secret"] != "123456789:right": say(event="trouble", state="bad_secret"); sys.exit()
say(event="ready", name="atlas_bot", link="https://t.me/atlas_bot", chat=None)
if setup["check"]: sys.exit()
def replies():
    for line in sys.stdin:
        with (home / "out").open("a") as log: log.write(line)
    os._exit(0)
threading.Thread(target=replies, daemon=True).start()
seen = int(setup["cursor"] or 0)
while True:
    rows = (home / "in").read_text().splitlines() if (home / "in").exists() else []
    for n, text in enumerate(rows[seen:], seen + 1):
        say(event="message", cursor=str(n), id=str(n), sender="7", chat="70", at=int(time.time()), text=text)
    seen = max(seen, len(rows)); time.sleep(0.05)
`)
  const real=execFileSync('python3',['-c','import sys;print(sys.executable)'],{encoding:'utf8'}).trim()
  writeFileSync(join(bin,'python3'),`#!/bin/sh
case "$*" in *"'chat', 'exec'"*) exec "${real}" -u "${join(home,'chat.py')}";; esac
exec "${real}" "$@"
`,{mode:0o700})
  const say=(text:string)=>appendFileSync(join(home,'in'),text+'\n')
  const heard=()=>existsSync(join(home,'out'))?readFileSync(join(home,'out'),'utf8'):''
  const {desk}=await desktop(page,native.root,{HOME:home})
  try{
    await desk.trust(true)
    await desk.load(page)
    await page.getByRole('button',{name:'Phone',exact:true}).click()
    const sheet=page.getByRole('dialog',{name:'Phone access'})
    await sheet.getByRole('button',{name:'Chat apps'}).click()
    await expect(sheet.getByRole('button',{name:/Telegram/})).toBeVisible()
    await shot(page,'desk-chat-list')
    await sheet.getByRole('button',{name:'Turn on'}).click()
    await expect(sheet.getByRole('button',{name:'Turn off'})).toBeVisible({timeout:15_000})
    await sheet.getByRole('button',{name:/Telegram/}).click()
    await sheet.getByLabel('Bot token').fill('123456789:wrong')
    await sheet.getByRole('button',{name:'Connect Telegram'}).click()
    await expect(sheet.getByRole('alert')).toContainText('was not accepted')
    await sheet.getByLabel('Bot token').fill('123456789:right')
    await shot(page,'desk-chat-setup')
    await sheet.getByRole('button',{name:'Connect Telegram'}).click()
    await expect(sheet.getByRole('heading',{name:'Scan, then press Start'})).toBeVisible()
    await shot(page,'desk-chat-link')
    const typed=await sheet.getByLabel('Linking code').textContent()
    say('/start '+typed!.replace('-',''))
    await soon(page,expect=>expect(sheet.getByRole('heading',{name:'Your chat is linked'})).toBeVisible())
    await shot(page,'desk-chat-linked')
    say('status')
    await expect.poll(heard,{timeout:10_000}).toContain('1 waiting')
    // The token never comes back to the window or into the shared record.
    expect(await page.content()).not.toContain('123456789:right')
    expect(readFileSync(join(native.root,'.spool','remote.json'),'utf8')).not.toContain('123456789:right')

    await sheet.getByRole('button',{name:'Disconnect Telegram'}).click()
    await expect(sheet.getByRole('button',{name:/Telegram/})).toContainText('The easiest to set up')
    expect(existsSync(join(native.root,'.spool','chat','telegram.json'))).toBe(false)
  }finally{await desk.close()}
})
