// Pictures of two pages are evidence only if a difference in them comes from the pages.
import { expect, test } from '@playwright/test'
import { execFile } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs'
import { createServer, type Server } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

type Element={role:string;name:string}
type View={width:number;colors:string;before:string;after:string;differs:boolean;steady:boolean
  appeared:Element[];disappeared:Element[];renamed:{role:string;before:string;after:string}[]}
type Report={version:number;before:string;after:string;views:View[];blocked:string[]}

let folder:string,servers:Server[],open:number
test.beforeEach(()=>{folder=mkdtempSync(join(tmpdir(),'spool-compare-'));servers=[];open=0})
test.afterEach(()=>{
  for(const server of servers){server.closeAllConnections();server.close()}
  rmSync(folder,{recursive:true})
})

/** A made-up project with one page. `/live` stays open for as long as somebody looks. */
async function project(body:string,status=200){
  const server=createServer((request,response)=>{
    if(request.url==='/live'){
      open++
      response.on('close',()=>open--)
      response.writeHead(200,{'Content-Type':'text/event-stream'}).flushHeaders()
    }else if(request.url==='/away')response.writeHead(302,{Location:'http://away.invalid/picture.png'}).end()
    else if(request.url==='/')response.writeHead(status,{'Content-Type':'text/html'}).end(`<!doctype html><title>Page</title>
      <style>:root{color-scheme:light dark}</style><main>${body}</main>`)
    else response.writeHead(404).end()
  })
  servers.push(server)
  await new Promise<void>(ready=>server.listen(0,'127.0.0.1',ready))
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}/`
}

const compare=(before:string,after:string,out:string)=>new Promise<{code:number;said:string}>(done=>
  execFile(process.execPath,['scripts/page-compare.mjs','--before',before,'--after',after,'--out',out],
    (error,stdout,stderr)=>done({code:error?Number(error.code):0,said:stdout+stderr})))
const report=(out:string):Report=>JSON.parse(readFileSync(join(out,'report.json'),'utf8'))
/** A PNG has its width at this place. */
const width=(out:string,file:string)=>readFileSync(join(out,file)).readUInt32BE(16)

test('two pages give eight pictures, and each view tells what changed for whoever uses it',async()=>{
  const live='<script>new EventSource("/live")</script>'
  const before=await project(`<h1>Bill</h1><button>Pay: now</button><a href="#">Help</a>${live}`)
  const after=await project(`<h1>Bill</h1><button>Pay "later"</button><label>Code <input></label>${live}`)
  const out=join(folder,'out')
  const {code,said}=await compare(before,after,out)
  expect(code,said).toBe(0)
  const {views,...rest}=report(out)
  expect(rest).toEqual({version:1,before,after,blocked:[]})
  expect(views.map(view=>[view.width,view.colors])).toEqual([[390,'light'],[390,'dark'],[1440,'light'],[1440,'dark']])
  const pictures=views.flatMap(view=>[view.before,view.after])
  expect(readdirSync(out).sort()).toEqual([...new Set(pictures),'report.json'].sort())
  expect(pictures).toHaveLength(8)
  for(const view of views){
    expect(view).toMatchObject({differs:true,steady:true,
      renamed:[{role:'button',before:'Pay: now',after:'Pay "later"'}],
      disappeared:[{role:'link',name:'Help'}],appeared:[{role:'textbox',name:'Code'}]})
    for(const file of [view.before,view.after])expect(width(out,file)).toBe(view.width)
  }
  expect(readFileSync(join(out,views[0].before)).equals(readFileSync(join(out,views[1].before)))).toBe(false)
  // Nobody looks at the pages any more.
  await expect.poll(()=>open).toBe(0)
})

test('two pages that are the same show no difference and reach no other computer',async()=>{
  const same=`<p id="at"></p><img alt="Far" src="http://far.invalid/a.png"><img alt="Away" src="/away"><button>Save</button>
    <script>at.textContent=Date.now()</script>`
  const out=join(folder,'out')
  const {code,said}=await compare(await project(same),await project(same),out)
  expect(code,said).toBe(0)
  const {views,blocked}=report(out)
  expect(views).toHaveLength(4)
  for(const view of views)expect(view).toMatchObject({differs:false,appeared:[],disappeared:[],renamed:[]})
  expect(blocked).toEqual(['away.invalid','far.invalid'])
})

test('a page that cannot be shown is an error and leaves nothing behind',async()=>{
  const good=await project('<p>Good</p>'),out=join(folder,'out')
  const closed=await project('')
  servers.pop()!.close()
  const later=await project('<script>location="http://far.invalid/"</script>')
  for(const [address,why] of [
    [await project('<p>Good</p>',500),'500'],
    [closed,'did not load'],
    [good+'missing','404'],
    [later,'did not load'],
    ['http://example.invalid/','not a page of this computer'],
    ['http://127.0.0.1.example.invalid/','not a page of this computer'],
    ['file:///etc/hosts','not a page of this computer'],
    ['nothing','not a page of this computer'],
    [good.replace('//','//me:SECRET@'),'Leave the name and the password out'],
  ]){
    const {code,said}=await compare(good,address,out)
    expect(code,said).toBe(2)
    expect(said).toContain(why)
    expect(said).not.toContain('SECRET')
    expect(existsSync(out)).toBe(false)
  }
  mkdirSync(out)
  const {code,said}=await compare(good,good,out)
  expect(code,said).toBe(2)
  expect(said).toContain('is there already')
  expect(readdirSync(out)).toEqual([])
})
