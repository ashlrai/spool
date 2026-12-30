import { type Page } from '@playwright/test'
import { test as base, expect } from './app'
import { spawn, execFileSync } from 'node:child_process'
import { createInterface } from 'node:readline'
import { join, resolve } from 'node:path'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import type { Operation, Snapshot, Workspace } from '../src/types'

const ext = process.platform==='win32'?'.exe':''
const host = /^host: (\S+)/m.exec(execFileSync('rustc',['-vV'],{encoding:'utf8'}))![1]
const bridge = resolve('src-tauri','target','debug','examples','desktop_test'+ext)
export const engine = resolve('src-tauri','binaries','spool-'+host+ext)

type Frame = {token:string;request:Operation}
type Ticket = {resolve:(data:unknown)=>void; reject:(error:Error)=>void}

export function nativeBridge(root:string,extra:Record<string,string>={}) {
  // Even if Spool is connected on the developer's machine, synthetic Slack
  // threads must never reach a workspace, and the developer's own keys are not
  // part of a test. Windows env names ignore case. What a test builds goes with it.
  // An agent that runs the tests stands for a person in them.
  const env={...Object.fromEntries(Object.entries(process.env).filter(([key])=>!/^SPOOL_(SLACK_TOKEN|WORKER)$|_API_KEY$/i.test(key))),
    HOME:join(root,'..'),XDG_CACHE_HOME:join(root,'..','cache'),XDG_CONFIG_HOME:join(root,'..','config'),SPOOL_TEST_NOTIFY:join(root,'macos')}
  // What the developer works on beside this is not part of a test either.
  mkdirSync(join(root,'..','config','spool'),{recursive:true})
  writeFileSync(join(root,'..','config','spool','outside.json'),'{"off":true}')
  const child=spawn(bridge,[],{cwd:root,env:{...env,SPOOL_TEST_ENGINE:engine,...extra},stdio:['pipe','pipe','inherit']})
  const pending=new Map<number,Ticket>()
  let seq=0,closing=false
  function rejectAll(err:Error){
    for(const ticket of pending.values())ticket.reject(err)
    pending.clear()
  }
  const closed=new Promise<void>(resolve=>{
    child.once('error',rejectAll)
    child.once('close',code=>{rejectAll(new Error('Native bridge exited '+code));resolve()})
  })
  child.stdin.on('error',rejectAll)
  createInterface({input:child.stdout}).on('line',line=>{
    // The bridge ends with its input, even in the middle of an answer.
    if(closing)return
    const {seq,data,error}=JSON.parse(line)
    const ticket=pending.get(seq)
    if(!ticket)throw new Error('Unknown bridge reply')
    pending.delete(seq)
    if(error)ticket.reject(new Error(error))
    else ticket.resolve(data)
  })
  function invoke<T>({token,request}:Frame){
    return new Promise<unknown>((resolve,reject)=>{
      if(!child.stdin.writable)return reject(new Error('Native bridge unavailable'))
      pending.set(++seq,{resolve,reject})
      child.stdin.write(JSON.stringify({seq,token,request})+'\n')
    }) as Promise<T>
  }
  /** `change` can turn what the engine said into what it takes a year to get. */
  async function load(page:Page,change=async(_:Operation,said:unknown)=>said){
    await page.exposeFunction('spoolDispatch',async(frame:Frame)=>change(frame.request,await invoke(frame)))
    // The deployed build has no browser fallback and no network command port.
    await page.addInitScript(()=>{
      const target=window as unknown as {spoolDispatch:(input:Frame)=>Promise<unknown>}
      Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:Frame)=>{
        if(command!=='dispatch')throw Error('Unknown invocation')
        return target.spoolDispatch(frame)
      }}})
    })
    await page.goto('/')
  }
  async function trust(allIn=false) {
    const ws=await invoke<Workspace>({token:'',request:{op:'bootstrap'}})
    return invoke<Workspace>({token:ws.token,request:{op:'settings',access:{trusted:true,allIn,autoRefresh:false}}})
  }
  return {
    root,load,invoke,trust,
    cli:(...args:string[])=>JSON.parse(execFileSync(engine,args,{cwd:root,env,encoding:'utf8'})),
    input:(body:unknown,...args:string[])=>JSON.parse(execFileSync(engine,args,{cwd:root,env,input:JSON.stringify(body),encoding:'utf8'})),
    async close(){closing=true;child.stdin.end();await closed},
  }
}

/** The bridge ends in the middle of an answer, and the engine it asked still writes for a moment.
 * `maxRetries` tries only the folder again, not what came into it meanwhile. */
async function gone(folder:string){
  for(const end=Date.now()+10_000;;)try {
    return rmSync(folder,{force:true,recursive:true,maxRetries:3})
  } catch(err) {
    if(Date.now()>end)throw err
    await new Promise(done=>setTimeout(done,50))
  }
}

export const test=base.extend<{native:ReturnType<typeof nativeBridge>}>({
  native:async({page,baseURL},use)=>{
    // Exercise paths containing spaces while displaying a stable project name.
    const sandbox=mkdtempSync(join(tmpdir(),'spool desktop '))
    const root=join(sandbox,'Atlas')
    mkdirSync(root)
    const native=nativeBridge(root)
    const errors:string[]=[]
    page.on('pageerror',e=>errors.push(String(e)))
    // Fail even if an unintended network request was blocked by the test profile.
    const external:string[]=[]
    await page.route(/^https?:\/\//,route=>{
      const url=new URL(route.request().url())
      if(url.origin===new URL(baseURL!).origin)return route.fallback()
      external.push(url.origin)
      return route.abort()
    })
    try {await use(native)} finally {
      try {await native.close()} finally {await gone(sandbox)}
      expect(errors).toEqual([])
      expect(external).toEqual([])
    }
  }
})

/** From now on the page gets this answer, or this error, as if the factory had given it.
 * A snapshot is always one of right now, since the page drops what is older than the last true one. */
export const answer=(page:Page,op:Operation['op'],value:unknown,fails=false)=>page.evaluate(([op,value,fails])=>{
  const shell=(window as unknown as {__TAURI_INTERNALS__:{invoke:(command:string,frame:Frame)=>unknown}}).__TAURI_INTERNALS__,real=shell.invoke
  const now=()=>op==='snapshot'&&!fails?{...value as Snapshot,as_of:Math.floor(Date.now()/1000)}:value
  shell.invoke=(command,frame)=>frame.request.op===op?Promise[fails?'reject':'resolve'](now()):real(command,frame)
},[op,value,fails] as const)
export function createFleet(root:string) {
  const python=process.platform==='win32'?'python':'python3'
  const helper=resolve('tests','worker.py')
  const cmd=(name:string)=>[python,'-I','-S',helper,root,name]
  const worker=(group:string,name:string)=>({group,command:cmd(name),probe:true,units:1,context_bytes:32768,capabilities:['code','review']})
  const observed={kind:'observed',limit:10000,max_age_seconds:300}
  const windows={'claude-week':observed,'google-week':observed,'codex-primary':observed,'fable':observed}
  const resources={codex:worker('openai','codex'),claude:worker('anthropic','claude'),fable:{...worker('anthropic','fable'),windows:['fable']},agy:worker('google','agy'),local:worker('workstation','local')}
  const group=(...windows:string[])=>({billing:'subscription',limit:10000,slots:2,windows})
  const solo=Object.fromEntries(Object.keys(resources).map(writer=>[writer,{writer}]))
  writeFileSync(join(root,'pool.json'),JSON.stringify({
    version:1,default:'local',resources,windows,
    collectors:{test:{command:cmd('meter'),windows:Object.keys(windows)}},
    groups:{
      workstation:{billing:'local',spare:false,limit:100,slots:2}, openai:group('codex-primary'),
      anthropic:group('claude-week'),google:group('google-week'),
    },
    actions:{...solo,team:{writer:'local',readers:['codex','claude']}},
  }))
  writeFileSync(join(root,'value.txt'),'before\n')
  writeFileSync(join(root,'mission.json'),JSON.stringify({
    version:1,family:'repair',goal:'Replace the placeholder value and pass both checks.',
    root:'.',files:['value.txt'],writable:['value.txt'],verify:cmd('verify'),
    guards:[{verify:cmd('guard'),timeout_ms:5000}],verify_files:[],allow_resources:['local'],budget:2,attempts:2,timeout_ms:12000,
  }))
}
/** A shift whose agent goes on with its call until the file `hold` is gone. */
async function busy(root:string,jobs=1){
  const holding=join(root,'holding')
  rmSync(holding,{force:true})
  writeFileSync(join(root,'hold'),'')
  // With the options of the app, as only a shift with the same ones goes on with the job.
  const shift=spawn(engine,['queue','work','--jobs',String(jobs),'--live','--learn'],{cwd:root,stdio:'ignore',
    env:{...process.env,HOME:join(root,'..'),XDG_CACHE_HOME:join(root,'..','cache'),XDG_CONFIG_HOME:join(root,'..','config')}})
  const closed=new Promise(done=>shift.once('close',done))
  await expect.poll(()=>existsSync(holding),{timeout:20_000}).toBe(true)
  return {shift,closed}
}
/** A shift that is killed in the middle of a call. */
export async function dieDuringCall(root:string){
  const {shift,closed}=await busy(root)
  shift.kill('SIGKILL')
  await closed
}
/** Another factory of the same person. */
export function neighbour(native:ReturnType<typeof nativeBridge>,name:string){
  const root=join(native.root,'..',name)
  mkdirSync(root)
  createFleet(root)
  const run=(...args:string[])=>native.cli('--pool',join(root,'pool.json'),...args)
  run('factories')
  return {
    /** Work on this many jobs, until the returned function lets them end. */
    async work(jobs=1){
      for(let i=0;i<jobs;i++)run('queue','add',join(root,'mission.json'),'--id','job-'+i)
      const {closed}=await busy(root,jobs)
      // The app keeps its list for a while. Who asks for the list gets a new one.
      await native.invoke({token:'',request:{op:'factories'}})
      return ()=>{rmSync(join(root,'hold'),{force:true});return closed}
    },
  }
}
