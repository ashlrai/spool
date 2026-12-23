import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import type { Job, Operation, Reading, Snapshot, Worker } from '../src/types'

// A made-up fleet. No engine, account or provider is contacted.
const now=Math.floor(Date.now()/1000)
const agent=(group:string,more:Partial<Worker>={}):Worker=>({group,billing:'subscription',peer:null,remote:false,windows:[],probe:true,state:'ready',blocked:null,model:null,channel:null,
  capabilities:[],slot_limit:4,units:1,context_bytes:4096,observation:{state:'available',evidence:'worker_ready',checked_at:now-1},
  funding:{free_slots:1,funded:2,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]},...more}) as Worker
const reading=(bps:number)=>({kind:'observed',limit:10000,remaining:bps,used:10000-bps,observed_at:now-40,observed_remaining_bps:bps,reset_at:now+90000,expires_at:null,
  valid_until:now+800,expired:false,error:null}) as unknown as Reading
/** A job with a call that `worker` has, or one whose checks run if there is no call. */
const job=(id:string,worker:string,calling=true)=>({id,run:'q-'+id,pool_sha256:'b'.repeat(64),status:'running',writer:worker,units:1,handoffs:0,priority:0,updated_at:now-60,submitted_ns:0,
  calling:calling?{workers:[worker],role:'writer',step:2,at:now-60}:null}) as unknown as Job

async function boot(page:Page,change:(s:Snapshot)=>void=()=>{},theme='light'){
  const snapshot={pool_sha256:'b'.repeat(64),as_of:now,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    model_sources:[],recovery_windows:[],collectors:{},disabled_workers:{},mix:{calls:{}},actions:{},eligible_actions:{},groups:{},
    windows:{'claude-week':reading(5400),'codex-primary':reading(0)},
    workers:{claude:agent('claude',{windows:['claude-week']}),grok:agent('grok'),codex:agent('codex',{windows:['codex-primary']}),sonnet:agent('claude',{windows:['claude-week']})},
    queue:{counts:{running:3},all_counts:{},units:0,consumer_active:true,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,
      jobs:[job('first','claude'),job('second','grok'),job('third','grok',false)]}} as unknown as Snapshot
  change(snapshot)
  await page.exposeFunction('lookFixture',(frame:{request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Demo factory',file:'/test/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:true,autoRefresh:false,rolling:[]}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='activity')return {as_of:now,since:0,runs:[],unreadable:0,truncated:false,hands_stopped:false}
    if(r.op==='snapshot')return snapshot
    if(r.op==='trace')return []
    return null
  })
  await page.addInitScript(theme=>{
    localStorage.setItem('theme',theme)
    const shell=window as unknown as {lookFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.lookFixture(frame)}})
  },theme)
  await page.goto('/')
  await expect(page.getByRole('heading',{name:'Fleet',exact:true})).toBeVisible()
}
const beads=(page:Page)=>page.getByRole('group',{name:'Agents at work'}).getByRole('button')
const beside=(page:Page)=>page.getByRole('list',{name:'Agents beside it'}).getByRole('button')
/** Whether a bead is somewhere else after some steps. */
const moves=(page:Page)=>page.evaluate(async()=>{
  const at=()=>[...document.querySelectorAll<HTMLElement>('.bead')].map(b=>b.style.transform).join(),before=at()
  await new Promise(done=>setTimeout(done,400))
  return at()!==before
})

test('who works is a bead on the loop, who could stands beside it, and both lead there',async({page})=>{
  await boot(page)
  // One agent with two jobs is there twice, also while the checks of a job run.
  await expect(beads(page)).toHaveCount(3)
  expect(await beads(page).evaluateAll(all=>all.map(b=>b.getAttribute('aria-label')))).toEqual(
    expect.arrayContaining(['Claude, first. Show its steps','Grok, second. Show its steps','Grok, third, running checks. Show its steps']))
  await expect(beside(page)).toHaveCount(2)
  // The thread around an agent is as long as what is left, and an empty one has none.
  await expect(beside(page).and(page.getByLabel(/^Claude Sonnet, .*54% left$/)).locator('.left')).toHaveAttribute('stroke-dasharray','54 100')
  await expect(beside(page).and(page.getByLabel(/^Codex, .*0% left$/)).locator('.left')).toHaveCount(0)
  await beads(page).and(page.getByLabel(/^Claude, first/)).click()
  await expect(page.getByRole('dialog',{name:'first'}).getByRole('button',{name:'Trace'})).toHaveAttribute('aria-pressed','true')
  await page.keyboard.press('Escape')
  await beside(page).and(page.getByLabel(/^Codex/)).click()
  await expect(page.getByRole('dialog',{name:'Codex'})).toBeVisible()
})

test('every bead stays on the thread, on top of it, all the way round',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await page.clock.install()
  await boot(page)
  const seen=new Set<string>()
  for(let part=0;part<8;part++){
    const [on,at]=await page.locator('.bead').evaluateAll(all=>{
      const svg=document.querySelector<SVGSVGElement>('.loopTrack>svg')!,at=all.map(b=>{const {left,top,width,height}=b.getBoundingClientRect();return [left+width/2,top+height/2]})
      return [all.map((b,i)=>{
        const [x,y]=at[i],here=new DOMPoint(x,y).matrixTransform(svg.getScreenCTM()!.inverse())
        // The middle of a bead is at most a unit from the middle of the thread, which is 26 wide.
        const near=[...svg.querySelectorAll<SVGPathElement>('.loopFront,.loopBack')].some(path=>{
          for(let s=0,n=path.getTotalLength();s<=n;s+=.5){const p=path.getPointAtLength(s);if(Math.hypot(p.x-here.x,p.y-here.y)<1)return true}
          return false
        })
        return near&&b.contains(document.elementFromPoint(x,y))
      }),at.join()] as const
    })
    expect(on,'part '+part).toEqual([true,true,true])
    seen.add(at)
    await page.clock.runFor(22_500)
  }
  expect(seen.size).toBe(8)
})

test('the loop moves only while agents work and somebody can see it',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await boot(page)
  await expect.poll(()=>moves(page)).toBe(true)
  // Nothing else on Home moves by itself.
  expect(await page.evaluate(()=>document.getAnimations().filter(a=>a.playState==='running').length)).toBe(0)
  // It waits for a hand and for the focus.
  await beads(page).first().hover({force:true})
  await expect.poll(()=>moves(page)).toBe(false)
  await page.mouse.move(5,5)
  await expect.poll(()=>moves(page)).toBe(true)
  await beads(page).first().focus()
  await expect.poll(()=>moves(page)).toBe(false)
  await beads(page).first().blur()
  await expect.poll(()=>moves(page)).toBe(true)
  const hide=(hidden:boolean)=>page.evaluate(hidden=>{Object.defineProperty(document,'hidden',{configurable:true,get:()=>hidden});document.dispatchEvent(new Event('visibilitychange'))},hidden)
  await hide(true)
  expect(await moves(page)).toBe(false)
  await hide(false)
  expect(await moves(page)).toBe(true)
  await page.setViewportSize({width:1440,height:300})
  await page.locator('main').evaluate(el=>el.scrollTo(0,el.scrollHeight))
  await expect.poll(()=>moves(page)).toBe(false)
  await page.locator('main').evaluate(el=>el.scrollTo(0,0))
  await expect.poll(()=>moves(page)).toBe(true)
  await page.emulateMedia({reducedMotion:'reduce'})
  await expect.poll(()=>moves(page)).toBe(false)
})

test('the loop stands still once the queue has stopped',async({page})=>{
  await page.emulateMedia({reducedMotion:'no-preference'})
  await boot(page,s=>{s.queue.consumer_active=false})
  await expect(beads(page)).toHaveCount(3)
  expect(await moves(page)).toBe(false)
})

test('without an agent Home says once how to start',async({page})=>{
  await boot(page,s=>{s.workers={};s.windows={};s.queue.jobs=[];s.queue.consumer_active=false})
  await expect(page.getByText('No agent is turned on yet. Connect an account, or turn one on in Resources.')).toBeVisible()
  await expect(beside(page)).toHaveCount(0)
  await expect(page.getByRole('heading',{name:'Fleet map'})).toHaveCount(0)
  await page.getByRole('button',{name:'Connect an account'}).click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.keyboard.press('Escape')
  // The bead with the plus is a second way for the pointer.
  await page.locator('.bead.free').click()
  await expect(page.getByRole('dialog')).toBeVisible()
})

test('more agents than the loop has room for are counted, and the rest are in Live',async({page})=>{
  await boot(page,s=>{s.queue.jobs=Array.from({length:30},(_,i)=>job('job-'+i,['claude','grok','codex'][i%3]))})
  await expect(beads(page)).toHaveCount(17)
  const boxes=await beads(page).evaluateAll(all=>all.map(b=>b.getBoundingClientRect()).map(r=>[r.x+r.width/2,r.y+r.height/2,r.width]))
  // No two of them cover each other.
  for(const [i,[x,y,wide]] of boxes.entries())for(const [u,v] of boxes.slice(i+1))expect(Math.hypot(x-u,y-v)).toBeGreaterThan(wide*.8)
  await page.getByRole('button',{name:'+14',exact:true}).click()
  await expect(page.getByRole('heading',{name:'Live',exact:true,level:1})).toBeVisible()
})

test('the letters and the text face come with the app, and figures stand in columns',async({page})=>{
  await boot(page)
  const drawn=await page.evaluate(async()=>{
    await document.fonts.ready
    const width=(font:string,text:string)=>{const c=document.createElement('canvas').getContext('2d')!;c.font=font;return c.measureText(text).width}
    return {loaded:[...document.fonts].map(f=>f.family.replaceAll('"','')+' '+f.status).sort(),
      figures:['100px Spool','430 100px "Hanken Grotesk"','650 100px "Hanken Grotesk"'].map(font=>new Set([...'0123456789'].map(n=>Math.round(width(font,n)))).size)}
  })
  expect(drawn).toEqual({loaded:['Hanken Grotesk loaded','Spool loaded'],figures:[1,1,1]})
  const face=(name:string)=>page.getByRole('heading',{name,exact:true}).last().evaluate(el=>getComputedStyle(el).fontFamily.split(',')[0].replaceAll('"',''))
  expect(await face('Fleet')).toBe('Spool')
  expect(await face('Recent work')).toBe('Hanken Grotesk')
  // Where the app speaks it has its letters. The name of a thing stays as its owner wrote it.
  await page.getByRole('button',{name:'New job'}).first().click()
  expect(await face('New job')).toBe('Spool')
  await page.keyboard.press('Escape')
  await beside(page).and(page.getByLabel(/^Codex/)).click()
  expect(await face('Codex')).toBe('Hanken Grotesk')
})

test('the dye in the sidebar is where you are',async({page})=>{
  await boot(page)
  const off=()=>page.locator('.navList').evaluate(list=>{
    const dye=getComputedStyle(list,'::after'),here=list.querySelector('[aria-current] svg')!.getBoundingClientRect(),box=list.getBoundingClientRect()
    return Math.max(Math.abs(box.top+parseFloat(dye.top)+new DOMMatrix(dye.transform).m42+parseFloat(dye.height)/2-here.top-here.height/2),
      Math.abs(box.left+parseFloat(dye.left)+parseFloat(dye.width)/2-here.left-here.width/2))
  })
  for(const density of ['roomy','compact']){
    await page.locator('html').evaluate((el,density)=>{el.dataset.density=density},density)
    for(const place of ['Work','Insights','Home']){
      await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:place,exact:true}).click()
      expect(await off(),place+', '+density).toBeLessThan(1)
    }
  }
  // This page is in none of the places.
  await visit(page,'Contribute')
  expect(await page.locator('.navList').evaluate(list=>getComputedStyle(list,'::after').opacity)).toBe('0')
})

test('every text reaches 4.5 to 1 in all shades and accents',async({page})=>{
  await boot(page)
  const weak=await page.evaluate(()=>{
    const root=document.documentElement,probe=document.body.appendChild(document.createElement('i')),low:string[]=[]
    const light=(name:string)=>{
      probe.style.color=name.startsWith('#')?name:'var(--'+name+')'
      const [r,g,b]=getComputedStyle(probe).color.match(/\d+/g)!.map(v=>Number(v)/255).map(v=>v<=.03928?v/12.92:((v+.055)/1.055)**2.4)
      return .2126*r+.7152*g+.0722*b
    }
    const sheets=['paper','bg','float','hover']
    const pairs=[...['ink','text','soft','quiet','brand','good','warn','bad','teal'].flatMap(text=>sheets.map(sheet=>[text,sheet])),
      ['brand','haze'],['brand','tint'],['ink','tint'],['good','ok-bg'],['warn','warn-bg'],['bad','bad-bg'],['#fff','solid'],['#fff','solid-hover']]
    for(const [theme,shade] of [['light',''],['dark',''],['dark','dim']])for(const accent of ['indigo','woad','verdigris','cochineal','walnut','graphite']){
      Object.assign(root.dataset,{theme,shade,accent})
      for(const [text,sheet] of pairs){
        const [a,b]=[light(text),light(sheet)].sort((x,y)=>y-x),ratio=(a+.05)/(b+.05)
        if(ratio<4.5)low.push([accent,shade||theme,text,'on',sheet,ratio.toFixed(2)].join(' '))
      }
    }
    return [...new Set(low)]
  })
  expect(weak).toEqual([])
})
