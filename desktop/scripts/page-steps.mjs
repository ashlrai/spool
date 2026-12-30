// Runs steps on a page of this computer and says whether what they expect is there.
//   node desktop/scripts/page-steps.mjs http://127.0.0.1:5173/ --steps steps.json [--screenshot last.png]
// The steps are a list. At least one has to expect something, so this can be the `verify` of a mission:
//   [{"do":"fill","label":"Your name","value":"Ada"},
//    {"do":"click","role":"button","name":"Send"},
//    {"do":"expect_text","text":"Thank you"},
//    {"do":"expect_visible","role":"heading","name":"Done"},
//    {"do":"snapshot"}]
// Each step prints a line of JSON, and the last line has the accessible elements at the end. A step that
// goes wrong is the last one. The exit code is 0 if all went well, 1 if something expected was not there,
// and 2 if the file, the page or the browser failed. What a step fills in is not printed again, but a
// screenshot can show it. The page reaches no other computer. Only on a Mac, where this is Safari's
// engine, its own server could still send it on to one.
import { existsSync, readFileSync, realpathSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'
import * as playwright from '@playwright/test'

const MOST={bytes:65_536,steps:50,snapshot:20_000}, STEP=5_000, ALL=60_000
/** What each step needs beside `do`. */
const STEPS={snapshot:[],click:['role','name'],fill:['label','value'],expect_text:['text'],expect_visible:['role','name']}

/** Whether an address is on this computer. */
function local(url){
  const {protocol,hostname}=new URL(url)
  return /^(https?|wss?):$/.test(protocol)&&/^(localhost|127(\.\d+){3}|\[::1\])$/.test(hostname)
}

/** A browser without a profile. Whoever opens it closes it. */
function browse(){
  // As in the tests of the app: Safari's engine on a Mac, a Chromium elsewhere.
  const chrome=process.env.SPOOL_TEST_CHROME, webkit=!chrome&&process.platform==='darwin'
  // A browser follows a redirect without asking a route again. This stops it there, too.
  const args=['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.*, EXCLUDE ::1, EXCLUDE [::1]']
  return playwright[webkit?'webkit':'chromium'].launch(webkit?{}:{executablePath:chrome||undefined,args})
}

/** A new context in which every other computer is out of reach. */
async function room(browser){
  const context=await browser.newContext({acceptDownloads:false,serviceWorkers:'block'})
  context.setDefaultTimeout(STEP)
  const away=url=>!/^(data|blob|about):$/.test(url.protocol)&&!local(url)
  await context.route(away,route=>route.abort())
  await context.routeWebSocket(away,socket=>socket.close())
  return context
}

/** Opens it, or says why not. */
async function open(context,url){
  const page=await context.newPage()
  // An error without a text does not load in Chromium, but it did answer.
  let status
  page.on('response',answer=>{if(answer.request().isNavigationRequest())status=answer.status()})
  const answer=await page.goto(url).catch(()=>null)
  if(!answer?.ok()||!local(page.url()))throw new Error(status?`the page answered ${status}`:'the page did not load')
  return page
}

function read(file){
  const raw=readFileSync(file)
  if(raw.length>MOST.bytes)throw new Error(`the steps can have ${MOST.bytes} bytes`)
  let steps
  // Its own words would repeat a piece of the file.
  try{steps=JSON.parse(raw)}catch{throw new Error('the steps are not JSON')}
  if(!Array.isArray(steps)||steps.length>MOST.steps)throw new Error(`the steps have to be a list of at most ${MOST.steps}`)
  steps.forEach((step,index)=>{
    const needs=Object.hasOwn(STEPS,step?.do)&&STEPS[step.do]
    const fits=key=>typeof step[key]==='string'&&(key==='value'||(key==='role'?/^[a-z]+$/:/\S/).test(step[key]))
    const good=needs&&Object.keys(step).length===needs.length+1&&needs.every(fits)
    if(!good)throw new Error(`step ${index+1} is none of: `+Object.entries(STEPS).map(([name,keys])=>[name,...keys].join(' ')).join(', '))
  })
  if(!steps.some(step=>step.do.startsWith('expect_')))throw new Error('no step expects anything, so this would prove nothing')
  return steps
}

/** Leaves out what was filled in, also as a page or an address writes it. */
function hider(steps){
  const said=steps.filter(step=>step.do==='fill').flatMap(({value})=>[value,JSON.stringify(value).slice(1,-1),
    value.replace(/\s+/g,' ').trim(),encodeURIComponent(value),encodeURIComponent(value).replaceAll('%20','+')])
  const all=[...new Set(said)].filter(Boolean).sort((a,b)=>b.length-a.length)
  return text=>all.reduce((text,value)=>text.replaceAll(value,'[filled]'),text)
}

async function act(page,step){
  const shown=found=>found.filter({visible:true}).first().waitFor()
  const role=()=>page.getByRole(step.role,{name:step.name,exact:true})
  if(step.do==='click')return role().click()
  if(step.do==='fill')return page.getByLabel(step.label,{exact:true}).fill(step.value)
  if(step.do==='expect_visible')return shown(role())
  // Part of a text is enough, but with the same capital letters.
  const text=step.text.trim().replace(/[.*+?^${}()|[\]\\]/g,'\\$&').replace(/\s+/g,'\\s+')
  return shown(page.getByText(new RegExp(text)))
}

async function main(){
  const {values,positionals}=parseArgs({allowPositionals:true,options:{steps:{type:'string'},screenshot:{type:'string'}}})
  if(positionals.length!==1||!values.steps)throw new Error('it needs the address of a page and --steps FILE')
  const [url]=positionals, steps=read(values.steps), hide=hider(steps), end=Date.now()+ALL
  if(!URL.canParse(url)||!/^https?:/.test(url)||!local(url))throw new Error('the page has to be on this computer, such as http://127.0.0.1:5173/')
  if(values.screenshot&&existsSync(values.screenshot))throw new Error('the file of --screenshot is there already')
  const say=row=>console.log(JSON.stringify(row,(key,value)=>typeof value==='string'&&key!=='do'?hide(value):value))
  const browser=await browse()
  try{
    const context=await room(browser), page=await open(context,url)
    const snapshot=async()=>{
      const all=hide(await page.locator('body').ariaSnapshot())
      return {snapshot:all.slice(0,MOST.snapshot),...(all.length>MOST.snapshot&&{cut:true})}
    }
    let code=0
    for(const [index,step] of steps.entries()){
      const {value:_,...row}=step
      try{
        if(Date.now()>end)throw new Error()
        const more=step.do==='snapshot'?await snapshot():void await act(page,step)
        say({step:index+1,...row,ok:true,...more})
      }catch{
        // The words of the browser would repeat what was filled in.
        const late=Date.now()>end, expects=step.do.startsWith('expect_')
        code=expects&&!late?1:2
        const why=late?`all steps took more than ${ALL/1000} s`:`within ${STEP/1000} s `+(expects?'it was not there':'there was not exactly one element to do this to')
        say({step:index+1,...row,ok:false,why})
        break
      }
    }
    say({ok:!code,...await snapshot()})
    if(values.screenshot)writeFileSync(values.screenshot,await page.screenshot(),{flag:'wx'})
    return code
  }finally{await browser.close()}
}

if(realpathSync(process.argv[1])===fileURLToPath(import.meta.url)){
  // Whatever cuts it short, nothing has passed until all steps have.
  process.exitCode=2
  main().then(code=>{process.exitCode=code},error=>console.error(JSON.stringify({error:String(error.message).split('\n')[0]})))
}
