// The command runs as an agent runs it, against a form on this computer.
import { execFile } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { createServer, type Server } from 'node:http'
import type { AddressInfo } from 'node:net'
import { networkInterfaces } from 'node:os'
import { expect, test } from '@playwright/test'

const form=`<!doctype html><title>Order</title><h1>Order</h1>
<form><label>Your name <input></label><button>Send</button></form><p id="said"></p>
<script>document.forms[0].onsubmit=e=>{e.preventDefault();said.innerHTML='<b></b> <h2>Done</h2>';said.firstChild.textContent='Thank you, '+document.querySelector('input').value}</script>`
const name='Ada "Q" L'
const fill={do:'fill',label:'Your name',value:name}, send={do:'click',role:'button',name:'Send'}

let server:Server, asked:string[], pages:Record<string,string>
const port=()=>(server.address() as AddressInfo).port, home=()=>`http://127.0.0.1:${port()}/`
test.beforeEach(async()=>{
  asked=[]; pages={'/':form}
  server=createServer((request,response)=>{
    asked.push(request.url!)
    const page=pages[request.url!]
    if(page?.startsWith('http'))response.writeHead(302,{location:page}).end()
    else response.writeHead(page===undefined?404:200,{'content-type':'text/html'}).end(page)
  }).on('upgrade',(request,socket)=>{asked.push(request.url!);socket.destroy()})
  await new Promise<void>(done=>server.listen(0,done))
})
test.afterEach(async()=>{
  // A browser that is left over would keep its connection.
  await expect.poll(()=>new Promise(done=>server.getConnections((_,open)=>done(open)))).toBe(0)
  await new Promise(done=>server.close(done))
})

async function run(url:string,steps:unknown,...more:string[]){
  const file=test.info().outputPath('steps.json')
  writeFileSync(file,typeof steps==='string'?steps:JSON.stringify(steps))
  const [code,out,error]=await new Promise<[number,string,string]>(done=>execFile(process.execPath,['scripts/page-steps.mjs',url,'--steps',file,...more],
    (error,out,said)=>done([error?Number(error.code):0,out,said])))
  return {code,out,error,rows:out.trim().split('\n').filter(Boolean).map(row=>JSON.parse(row))}
}

test('a fill, a click and what they lead to pass, and what was filled in is not repeated',async()=>{
  const picture=test.info().outputPath('last.png')
  const steps=[{do:'snapshot'},fill,send,{do:'expect_text',text:'Thank you,  Ada'},{do:'expect_visible',role:'heading',name:'Done'}]
  const {code,out,error,rows}=await run(home(),steps,'--screenshot',picture)
  expect({code,error},out).toEqual({code:0,error:''})
  expect(rows.map(({step,do:what,ok})=>[step,what,ok])).toEqual([[1,'snapshot',true],[2,'fill',true],[3,'click',true],[4,'expect_text',true],[5,'expect_visible',true],[undefined,undefined,true]])
  expect(rows[0].snapshot).toContain('- button "Send"')
  expect(rows[0].snapshot).not.toContain('Done')
  expect(rows[1]).toEqual({step:2,do:'fill',label:'Your name',ok:true})
  expect(rows[5].snapshot).toContain('- heading "Done" [level=2]')
  expect(rows[5].snapshot).toContain('Thank you, [filled]')
  expect(out).not.toContain('Q')
  expect(readFileSync(picture).subarray(1,4).toString()).toBe('PNG')
  // The next run writes over nothing.
  const again=await run(home(),steps,'--screenshot',picture)
  expect([again.code,again.out,again.error]).toEqual([2,'',expect.stringContaining('is there already')])
})

test('something expected that is not there is 1, and what cannot be done is 2',async()=>{
  const wrong=await run(home(),[{do:'expect_text',text:'thank you'},send])
  expect(wrong.code).toBe(1)
  expect(wrong.rows).toEqual([{step:1,do:'expect_text',text:'thank you',ok:false,why:'within 5 s it was not there'},{ok:false,snapshot:expect.stringContaining('Order')}])
  const hidden=await run(home(),[{do:'expect_visible',role:'heading',name:'Done'}])
  expect(hidden.code).toBe(1)
  const missing=await run(home(),[{do:'click',role:'button',name:'Sen'},{do:'expect_text',text:'Order'}])
  expect(missing.code).toBe(2)
  expect(missing.rows.map(row=>row.ok)).toEqual([false,false])
  const lost=await run(home()+'nowhere',[{do:'expect_text',text:'Order'}])
  expect([lost.code,lost.out,lost.error]).toEqual([2,'',expect.stringContaining('the page answered 404')])
})

test('another computer, a list that expects nothing and a damaged one open no page',async()=>{
  const good=[{do:'expect_text',text:'Order'}]
  for(const [url,steps,why] of [
    ['http://192.0.2.1/',good,'has to be on this computer'],
    ['http://127.0.0.1.example.com/',good,'has to be on this computer'],
    ['file:///etc/hosts',good,'has to be on this computer'],
    [home(),[send],'no step expects anything'],
    [home(),[],'no step expects anything'],
    [home(),[...good,{do:'press',key:'Enter'}],'step 2 is none of'],
    [home(),[...good,{...send,role:'button[pressed]'}],'step 2 is none of'],
    [home(),Array(51).fill(good[0]),'at most 50'],
    [home(),`[{"do":"fill","value":"${'secret'}`,'are not JSON'],
  ] as const)await test.step(why,async()=>{
    const {code,out,error}=await run(url,steps)
    expect([code,out,error]).toEqual([2,'',expect.stringContaining(why)])
    expect(error).not.toContain('secret')
  })
  expect(asked).toEqual([])
})

test('the page reaches no other computer',async({browserName})=>{
  // This one has another address, too, and nothing may get there.
  const other=Object.values(networkInterfaces()).flat().find(at=>at?.family==='IPv4'&&!at.internal)?.address
  test.skip(!other,'this computer has no other address')
  const away=`http://${other}:${port()}/away`
  await fetch(away)
  expect(asked.splice(0)).toEqual(['/away'])
  pages['/leave']=browserName==='chromium'?away:'http://127.0.0.1:1/'
  pages['/']=`<p id="said">Wait</p><img src="${away}"><script>
    new WebSocket('${away.replace('http','ws')}').onclose=()=>fetch('${away}',{mode:'no-cors'}).catch(()=>fetch('/leave',{mode:'no-cors'}).catch(()=>said.textContent='All of it stayed here'))</script>`
  const {code,out}=await run(home(),[{do:'expect_text',text:'All of it stayed here'}])
  expect(code,out).toBe(0)
  expect(asked.filter(url=>url!=='/favicon.ico')).toEqual(['/','/leave'])
})
