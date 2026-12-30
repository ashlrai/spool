// Measures every view against the rules in desktop/DESIGN.md, light and dark, in a narrow and a wide window.
import type { Page } from '@playwright/test'
import { expect, test } from './app'
import { beside, calm, demo as demoLoad, keeps, offered, stuck, talked } from './demo'
import { views } from '../src/model'
import type { Snapshot } from '../src/types'

const rules={
  size:'Text is 12, 13, 16 or 22 px, and from 28 where a page gives its answer. Spool\'s letters start at 22.',
  weight:'Text weighs 430. A name and what you press weigh 550, a head 630.',
  contrast:'Text differs from what is behind it by 4.5 to 1, from 24 px by 3.',
  distance:'Padding, margins and gaps are 4, 8, 12, 16, 24, 32, 48 or 64 px. 1 or 2 may correct what the eye sees.',
  rows:'All rows of a list are equally high, and their text begins at one edge.',
  cut:'No text is cut or covered. If a name can be too long, it ends in … and its title says all of it. Nothing scrolls sideways.',
  icon:'An icon is 16 px and a mark 20, or 24 beside a dialog\'s name. In small text both may be 12 or 16.',
  apart:'Two texts in one line never touch. There are 4 px between them, or a space. No dot stands between two facts: a comma, a column or room does.',
  line:'A line of text has at most 72 letters.',
  box:'No box stands in a box. Space or a line is enough.',
  filled:'One button in the window is filled: New job, or the main action of the dialog in front.',
  press:'What can be pressed is at least 28 px high. ::after can make a small one larger without moving anything.',
}
type Rule=keyof typeof rules
/** By what they are: a kind of row that stands on a page forty times counts once. */
type Breaks=Record<string,{rule:Rule;where:string;say:string}>

// How often a view breaks a rule today. A number may only go down: whoever repairs something writes the lower one here.
// A new view begins with what the parts it uses still break.
const today:Record<string,Partial<Record<Rule,number>>>={
}
/** What the factory says otherwise in a view. */
const others:Record<string,Record<string,unknown>>={Welcome:{bootstrap:null},Leftovers:keeps,'Nothing waits':calm,'Stands still':{snapshot:{...calm.snapshot as Snapshot,still:stuck}},'Choose who answers':{snapshot:offered},Talk:talked,'Steered elsewhere':{outside:beside},
  'Folder not read':{bootstrap:{barred:{id:'a'.repeat(16),name:'workshop',folder:'Documents',denied:true}}}}

/** A folder for a picture of every view, so before and after can be compared. */
const pictures=process.env.SPOOL_PICTURES

// The same demo, without waiting for the load event first: the next step waits for what it needs anyway.
const demo=async(page:Page,others?:Record<string,unknown>)=>{
  const goto=page.goto.bind(page)
  page.goto=(url,opts)=>goto(url,{...opts,waitUntil:'commit'})
  try{await demoLoad(page,others)}finally{page.goto=goto}
}
// The same way as `visit` in app.ts, but the search button is pressed in the page, which skips the pointer checks that cost most of a visit.
const visit=async(page:Page,name:string)=>{
  const button=page.locator('button.railLink.command')
  await button.waitFor()
  await button.evaluate(e=>(e as HTMLElement).click())
  await page.getByLabel('Search views, agents and jobs').fill(name)
  await page.keyboard.press('Enter')
}
const press=(page:Page,name:string|RegExp)=>page.getByRole('button',{name}).first().click()
const then=(name:string,next:string|RegExp)=>async(page:Page)=>{await visit(page,name);await press(page,next)}
const dialog='dialog[open]'
/** Every view, the part of the window that is its own and the way there. */
const all:[name:string,part:string,open:(page:Page)=>Promise<void>][]=[
  ['Frame','.rail,.topbar,.tabs,.leader',page=>visit(page,'Everything')],
  ...Object.values(views).map(name=>[name,'main',(page:Page)=>visit(page,name)] as typeof all[number]),
  ['Nothing waits','main',page=>visit(page,'Home')],
  ['Stands still','main',page=>visit(page,'Home')],
  ['Sign-ins','main',then('Connections','Sign-ins')],
  ['Offers','main',then('Usage','Offers')],
  ['Offer',dialog,async page=>{await visit(page,'Usage');await press(page,'Offers');await press(page,/^Credits with/)}],
  ['Mailbox','main',then('Shared memory',/^Local mailbox/)],
  ['Members','main',then('Shared memory',/^Members/)],
  ...['New job','Settings','Phone access','Switch factory','Leader order','Choose who answers'].map(name=>[name,dialog,(page:Page)=>visit(page,name)] as typeof all[number]),
  ['Agent',dialog,page=>visit(page,'opus')],
  ['Search',dialog,page=>press(page,'Search and commands')],
  ['By itself',dialog,then('Home',/by itself$/)],
  ['Queue controls',dialog,page=>press(page,'Stop')],
  ['Job',dialog,page=>visit(page,'fix-the-rounding')],
  ['Session',dialog,page=>visit(page,'invoices 387')],
  ['Notes',dialog,then('fix-the-rounding',/^Notes/)],
  ['Talk',dialog,page=>page.locator('.pool [data-account="chatgpt-dot"]').click()],
  ['Trace',dialog,then('fix-the-rounding','Trace')],
  ['Patch',dialog,then('fix-the-rounding','Patch')],
  ['Tool',dialog,then('Everything','Ollama')],
  ['Leftovers',dialog,then('Usage','Give them to a project')],
  ['New key',dialog,then('Everything','Add a key or an account')],
  ['New factory',dialog,then('Switch factory',/^Create a factory/)],
  ['Challenge',dialog,then('Contribute',/^An empty list/)],
  ['New message',dialog,async page=>{await visit(page,'Shared memory');await press(page,/^Local mailbox/);await press(page,'New message')}],
  ['New memory',dialog,then('Shared memory','New memory')],
  ['MCP setup',dialog,async page=>{await visit(page,'Shared memory');await press(page,/^Members/);await press(page,'MCP setup')}],
  ['Mail',dialog,async page=>{await visit(page,'Shared memory');await press(page,/^Local mailbox/);await press(page,/^Read message/)}],
  ['Connection',dialog,async page=>{await visit(page,'Connections');await page.locator('.cnEntry').first().click()}],
  ['Computer',dialog,then('Network','Link computer')],
  ['Mission',dialog,async page=>{await visit(page,'New job');await press(page,/^Open mission/);await page.getByText('I trust this mission').waitFor()}],
  ['Customize','[aria-label="Customize Spool"]',page=>press(page,'Customize')],
  ['Resource pool','.poolMenu',page=>press(page,'Arrange the resource pool')],
  ['Account','.tip',async page=>{await page.mouse.move(0,0);await page.locator('.pool .account').first().hover()}],
  ['Steered elsewhere','.leader',async page=>{
    // In a narrow window the leader is closed at first.
    const toggle=page.getByRole('button',{name:/^(Show|Hide) leader/})
    if((await toggle.getAttribute('aria-label'))?.startsWith('Show'))await toggle.click()
    await page.locator('.steering').waitFor()
  }],
  ['Welcome','main',async()=>{}],
  ['Folder not read','main',async()=>{}],
]

async function measureView(page:Page,part:string){
  if(part!=='.tip'){
    await page.mouse.move(0,0)
    await page.getByRole('tooltip').waitFor({state:'hidden'})
  }
  await page.locator(part).first().waitFor()
  // A page that still loads changes between two looks.
  for(let last='';;await page.waitForTimeout(50)){
    const breaks=await page.evaluate(look,part)
    const now=JSON.stringify(breaks)
    if(last===now)return breaks
    last=now
  }
}

for(const [name,part,open] of all)test(name,async({page})=>{
  const found:Breaks={}
  for(const width of [1440,900]){
    // So tall that all of a view is in it.
    await page.setViewportSize({width,height:3200})
    await (width===1440?demo(page,others[name]):page.reload({waitUntil:'commit'}))
    await open(page)
    Object.assign(found,await measureView(page,part))
    if(pictures)for(const theme of ['light','dark']){
      await page.setViewportSize({width,height:900})
      await page.evaluate(theme=>{document.documentElement.dataset.theme=theme;for(const e of document.querySelectorAll('*'))e.scrollTop=0},theme)
      await page.screenshot({path:`${pictures}/${name} ${width} ${theme}.png`})
    }
  }
  const report=Object.entries(rules).flatMap(([rule,says])=>{
    const breaks=Object.values(found).filter(b=>b.rule===rule), allowed=today[name]?.[rule as Rule]??0
    if(breaks.length<allowed)console.log(`${name} is better than written: ${rule}:${breaks.length} instead of ${allowed}`)
    return breaks.length>allowed?[`\n${says}\n${rule}:${breaks.length}, and at most ${allowed} is allowed:`,...breaks.map(b=>`  ${b.where} ${b.say}`)]:[]
  })
  // A log keeps only its beginning, so the first line has all of it: the page, the rule, how often, and where.
  const short=Object.keys(rules).flatMap(rule=>{
    const breaks=Object.values(found).filter(b=>b.rule===rule),allowed=today[name]?.[rule as Rule]??0
    return breaks.length>allowed?[`${rule} ${breaks.length} of at most ${allowed}: ${breaks.map(b=>b.where+' '+b.say).join('; ')}`]:[]
  }).join('. ')
  if(short)console.log(`${name} breaks ${short}`)
  if(report.length)throw Error(`${name} breaks ${short}\n${name} is further from desktop/DESIGN.md than before. Repair what is new, or as much of the old.\n`+report.join('\n'))
})

// The smallest window with very large text has this much room. The fleet map scrolls in its own box.
test('nothing is cut or touches in the least room there can be',async({page})=>{
  await page.setViewportSize({width:1440,height:2600})
  await demo(page)
  await page.setViewportSize({width:585,height:2600})
  const found:string[]=[]
  for(const [name,part,open] of all.filter(([name])=>['Home','Live','Queue','Changes','Everything','Usage','Analytics','Spend','Settings'].includes(name))){
    await page.reload({waitUntil:'commit'})
    await open(page)
    found.push(...Object.values(await measureView(page,part)).filter(b=>/cut|apart/.test(b.rule)&&!/\.tp/.test(b.where)).map(b=>`${name}: ${b.where} ${b.say}`))
  }
  expect(found).toEqual([])
})

test('view measurements dismiss incidental navigation tips',async({page})=>{
  await demo(page)
  await visit(page,'Analytics')
  await expect(page.getByRole('heading',{name:'Analytics',exact:true})).toBeVisible()
  // `visit` leaves the pointer there, and one that rests opens no tip.
  await page.mouse.move(700,500)
  await page.getByRole('button',{name:'Search and commands'}).hover()
  const tip=page.getByRole('tooltip')
  await expect(tip).toHaveText('Search and commands')
  await measureView(page,'main')
  await expect(tip).toBeHidden({timeout:0})
})

test('each rule finds what breaks it, and only that',async({page})=>{
  await page.setContent(`<style>:root{--solid:#3f4bd1;font:430 13px/1.5 sans-serif}*{margin:0}ul{padding:0}main{background:linear-gradient(#fff,#fff)}button{height:32px;border:0;padding:0 12px;font:inherit}</style><main class="page">
    <p class="size" style="font-size:14px">Text</p><p class="weight" style="font-weight:700">Text</p><p class="contrast" style="color:#888">Text</p><p class="distance" style="padding:7px 8px">Text</p>
    <ul class="rows"><li>Row<li>Row<li style="height:40px">Row</ul><p class="cut" style="width:30px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${'A long name. '.repeat(8)}</p><svg class="icon lucide" width="17" height="17"></svg><p class="apart"><b style="font-weight:550">Name</b><span>Next</span></p><p class="line" style="width:900px">${'Some words to read. '.repeat(20)}</p>
    <div class="outer" style="border:1px solid"><p class="box" style="border:1px solid">Text</p></div><button style="background:var(--solid);color:#fff">First</button>
    <button class="filled" style="background:var(--solid);color:#fff">Second</button><button class="press" style="height:20px">Small</button></main>`)
  const found=Object.values(await page.evaluate(look,'main'))
  expect(found.map(b=>b.where.split(/[. ]/)[1])).toEqual(found.map(b=>b.rule))
  expect(found.map(b=>b.rule).sort()).toEqual(Object.keys(rules).sort())
})

test('a mark says what the name beside it names: an account and its limits their tool, a model its maker',async({page})=>{
  const marks:[name:RegExp,mark:string][]=[[/^Claude subscription/,'claude-code'],[/^(Opus|Sonnet|Haiku|Fable) \d/,'claude'],
    [/^Claude( weekly| 5 hours|$)/,'claude-code'],[/^Google( weekly| 5 hours|$)/,'antigravity'],
    [/^Codex subscription/,'codex'],[/^GPT-/,'openai'],[/^Antigravity/,'antigravity'],[/^Gemini \d/,'gemini']]
  // In the loop, a known tool is the named subject even when its model is also named.
  const loopMarks:[name:RegExp,mark:string][]=[[/^Claude Code(?:[ (,:]|$)/,'claude-code'],[/^Codex(?:[ (,:]|$)/,'codex']]
  await demo(page)
  const seen=new Set<string>(),loopSeen=new Set<string>()
  for(const view of ['Home','Live','Queue','Changes','Everything','Usage','Analytics','Spend','opus','Settings']){
    await page.keyboard.press('Escape')
    await visit(page,view)
    await expect(page.locator('main img[data-brand]').first()).toBeVisible()
    // The name is the text after the mark. A mark that stands alone says it in its title.
    const pairs=await page.locator('main img[data-brand],dialog[open] img[data-brand],.leader img[data-brand],.rail img[data-brand]').evaluateAll(all=>all.map(img=>{
      let e:Element|null=img
      while(e&&!e.nextElementSibling?.textContent?.trim())e=e.parentElement?.matches('button,li,td,tr')?null:e.parentElement
      return [e?.nextElementSibling?.textContent??img.closest('[title]')?.getAttribute('title')??'',(img as HTMLElement).dataset.brand!,!!img.closest('.loop')] as const
    }))
    for(const [name,mark,loop] of pairs){
      const toolRule=loop&&loopMarks.find(([is])=>is.test(name.trim()))
      const rule=toolRule||marks.find(([is])=>is.test(name.trim()))
      // Do not allow a known loop mark to escape the generic check by losing its label.
      if(loop&&loopMarks.some(([,expected])=>mark===expected))expect(rule,name.trim()+' in '+view).toBeTruthy()
      if(!rule)continue
      if(toolRule)loopSeen.add(mark)
      expect(mark,name.trim()+' in '+view).toBe(rule[1])
      seen.add(mark)
    }
  }
  expect([...seen].sort()).toEqual([...new Set(marks.map(([,mark])=>mark))].sort())
  expect([...loopSeen].sort()).toEqual([...new Set(loopMarks.map(([,mark])=>mark))].sort())
})

/** Runs in the page, so it can use nothing from outside. */
async function look(part:string):Promise<Breaks>{
  await document.fonts.ready
  const sizes=[12,13,16,22], big=28, weights=[430,550,630], steps=[0,4,8,12,16,24,32,48,64]
  const out:Breaks={}, html=document.documentElement
  const shown=(e:Element)=>{const r=e.getBoundingClientRect();return r.width>1&&r.height>1&&e.checkVisibility({opacityProperty:true,visibilityProperty:true})}
  const within=(sel:string)=>[...document.querySelectorAll(part)].flatMap(root=>[...root.querySelectorAll(sel)]).filter(shown)
  const css=(e:Element)=>getComputedStyle(e)
  const where=(e:Element)=>{const at=e.closest('[class]:not([class=""])')!;return at.localName+'.'+at.classList[0]+(at===e?'':' '+e.localName)}
  const note=(rule:Rule,e:Element,say:string,text='')=>{
    out[rule+where(e)+say.split(/\d/)[0]]??={rule,where:where(e),say:say+(text&&' “'+text.trim().replace(/\s+/g,' ').slice(0,40)+'”')}
  }
  // The marks on the loop are as large as there is room for.
  for(const e of within('svg.lucide,img[data-brand]'))if(!e.closest('.loop,.loopTrack')){
    const w=e.getBoundingClientRect().width
    if(![12,16,20,24].some(n=>Math.abs(n-w)<.3)&&w<28)note('icon',e,`is ${Math.round(w*10)/10} px`)
  }
  /** The next smaller and larger step. */
  const either=(list:number[],n:number)=>[...new Set([Math.max(...list.filter(s=>s<=n),list[0]),Math.min(...list.filter(s=>s>=n),list[list.length-1])])].join(' or ')

  // Every text: its element, what it says, where it stands.
  const allEls=within('*')
  const texts=allEls.flatMap(e=>e.matches('option,title,style')?[]:[...e.childNodes].filter(n=>n.nodeType===3&&n.textContent!.trim()).map(n=>{
    const range=document.createRange();range.selectNodeContents(n)
    return {e,n,says:n.textContent!,at:range.getBoundingClientRect(),lines:[...range.getClientRects()]}
  }))
  for(const e of within('input:not([type=checkbox],[type=radio],[type=range]),textarea,select') as HTMLInputElement[])texts.push({e,n:e,says:e.value||e.placeholder||'',at:e.getBoundingClientRect(),lines:[]})

  for(const {e,says,lines} of texts){
    const s=css(e), px=+(parseFloat(s.fontSize)*(e instanceof SVGGraphicsElement?e.getScreenCTM()!.a:1)).toFixed(1), own=s.fontFamily.startsWith('Spool')
    if(px<big&&!(own?[22]:sizes).includes(px))note('size',e,px+' px, use '+(own?22:either(sizes,px)),says)
    if(!own&&!weights.includes(+s.fontWeight))note('weight',e,s.fontWeight+', use '+either(weights,+s.fontWeight),says)
    const wide=lines.map(l=>l.width), letters=Math.round(says.length/wide.reduce((a,b)=>a+b,0)*Math.max(...wide))
    // Where … cuts a line, it is still one line.
    if(new Set(lines.map(l=>Math.round(l.top))).size>1&&says.length>80&&letters>76)note('line',e,letters+' letters in a line',says)
  }

  // Text on what is behind it, in each scheme. The lines and shadows that the app draws as pictures do not count.
  const rgb=(c:string)=>{const n=c.match(/[\d.]+/g)!.map(Number);return [...n.slice(0,3).map(v=>c.startsWith('color')?v*255:v),n[3]??1]}
  const over=(a:number[],b:number[])=>[0,1,2].map(i=>a[i]*a[3]+b[i]*(1-a[3])).concat(1)
  const light=(c:number[])=>[.2126,.7152,.0722].reduce((sum,part,i)=>sum+part*(c[i]<=10.3?c[i]/3294.6:((c[i]/255+.055)/1.055)**2.4),0)
  const {theme,shade}=html.dataset
  for(const [name,...set] of [['light','light',''],['dim','dark','dim'],['dark','dark','']]){
    [html.dataset.theme,html.dataset.shade]=set
    for(const {e,says} of texts){
      if(e.closest(':disabled,[aria-disabled=true]'))continue
      const s=css(e), behind:number[][]=[];let solid=1
      for(let a:Element|null=e;a&&behind.at(-1)?.[3]!==1;a=a.parentElement){
        const c=css(a), b=rgb(c.backgroundColor)
        solid*=+c.opacity
        if(b[3])behind.push(b)
      }
      const paper=behind.reduceRight((under,b)=>over(b,under),[255,255,255,1]), [r,g,b,a]=rgb(e.localName==='text'?s.fill:s.color)
      const [x,y]=[light(over([r,g,b,a*solid],paper)),light(paper)].sort((x,y)=>y-x), ratio=(x+.05)/(y+.05), need=parseFloat(s.fontSize)<24?4.5:3
      if(ratio<need-.02)note('contrast',e,`is ${ratio.toFixed(1)} to 1 in ${name}, needs ${need}`,says)
    }
  }
  html.dataset.theme=theme;html.dataset.shade=shade

  for(const e of allEls){
    if(e.closest('svg')?.contains(e.parentElement))continue
    const s=css(e), sides=(name:string)=>['top','right','bottom','left'].map(side=>{
      // What auto makes of a margin is no choice.
      const auto=String((e as HTMLElement).computedStyleMap().get(name+'-'+side))==='auto'
      return auto?0:parseFloat(s.getPropertyValue(name+'-'+side))
    })
    const all:Record<string,number[]>={padding:sides('padding'),margin:sides('margin'),gap:/flex|grid/.test(s.display)&&e.children.length>1?[s.rowGap,s.columnGap].map(v=>parseFloat(v)||0):[]}
    for(const [name,values] of Object.entries(all)){
      const off=values.filter(v=>Math.abs(v)>2&&!steps.includes(Math.abs(v)))
      if(off.length)note('distance',e,`${name} ${values.map(v=>+v.toFixed(1)).join(' ')}, use ${[...new Set(off)].map(v=>either(steps,Math.abs(v))+' for '+Math.abs(+v.toFixed(1))).join(' and ')}`)
    }
  }

  for(const list of within('tbody,ul,ol,[role=list],[role=listbox],[role=listbox]>[role=group]')){
    const rows=[...list.children].filter(e=>shown(e)&&!e.matches('header,[role=group]')), at=rows.map(r=>r.getBoundingClientRect())
    if(rows.length<3||at.some((r,i)=>i&&r.top<at[i-1].bottom-2))continue
    const starts=rows.map((row,i)=>Math.min(...texts.filter(t=>row.contains(t.e)).map(t=>t.at.left-at[i].left))).filter(Number.isFinite)
    for(const [say,n] of [['rows are high',at.map(r=>r.height)],['text begins at',starts]] as [string,number[]][])
      if(Math.max(...n)-Math.min(...n)>1.5)note('rows',rows[0],say+' '+[...new Set(n.map(Math.round))].sort((a,b)=>a-b).join(', ')+' px')
  }

  const read=[...texts].sort((a,b)=>a.n.compareDocumentPosition(b.n)&4?-1:1)
  read.forEach(({e,says,lines},i)=>{
    if(/\s·\s|^·|·$/.test(says))note('apart',e,'has a dot between two facts',says)
    const next=read[i+1], a=lines.at(-1), b=next?.lines[0]
    // A mark such as a comma or a bracket belongs to its word.
    if(a&&b&&e!==next.e&&/[\w%)]$/.test(says)&&/^[\w$(]/.test(next.says)&&Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top)>a.height/2&&b.left>=a.right-2&&b.left<a.right+2)
      note('apart',e,'touches “'+next.says.trim().slice(0,24)+'”',says)
  })

  for(const {e,says,at} of texts){
    let right=at.right
    for(let a:Element|null=e;a&&a!==document.body;a=a.parentElement){
      const s=css(a), box=a.getBoundingClientRect()
      if(/auto|scroll/.test(s.overflow))break
      if(s.overflow==='visible'||at.right<=box.right+1&&at.bottom<=box.bottom+2)continue
      if(!e.closest('[title]')&&!a.querySelector('[title]'))note('cut',e,'is cut and has no title',says)
      right=box.right
      break
    }
    // What lets a press through is never found at its own place.
    const x=at.left+Math.min(at.width/2,20), y=at.top+at.height/2, front=css(e).pointerEvents==='none'?[]:document.elementsFromPoint(x,y)
    const cover=front.slice(0,Math.max(0,front.findIndex(h=>h.contains(e)||e.contains(h)))).find(h=>rgb(css(h).backgroundColor)[3]>.1)
    if(cover)note('cut',e,'is behind '+where(cover),says)
    if(right>innerWidth+1)note('cut',e,'leaves the window',says)
  }
  for(const e of allEls)if(/auto|scroll/.test(css(e).overflowX)&&e.scrollWidth>e.clientWidth+1&&!e.matches('pre,textarea,input,.diff'))note('cut',e,`scrolls sideways by ${e.scrollWidth-e.clientWidth} px in ${innerWidth}`)

  // A box has an edge or a ground of its own. What you press or fill in is none.
  const boxes=allEls.filter(e=>{
    if(e.closest('button,a,input,select,textarea,label,summary,kbd,code,pre,svg,.segmented,.badge')||!(e as HTMLElement).innerText.trim())return false
    const s=css(e), edges=['top','right','bottom','left'].filter(k=>parseFloat(s.getPropertyValue(`border-${k}-width`))&&rgb(s.getPropertyValue(`border-${k}-color`))[3]).length
    return edges>2||rgb(s.backgroundColor)[3]>.02&&parseFloat(s.borderTopLeftRadius)>0
  })
  for(const b of boxes){const outer=boxes.find(o=>o!==b&&o.contains(b));if(outer)note('box',b,'stands in '+where(outer))}

  const probe=document.body.appendChild(document.createElement('i'));probe.style.color='var(--solid)'
  const dye=css(probe).color;probe.remove()
  const filled=[...(document.querySelector('dialog[open]')??document).querySelectorAll('button,a')].filter(e=>shown(e)&&(e as HTMLElement).innerText.trim()&&css(e).backgroundColor===dye) as HTMLElement[]
  for(const e of filled.slice(1))note('filled',e,`is filled as well as “${filled[0].innerText.trim()}”: “${e.innerText.trim()}”`)

  for(const e of within('button,a[href],summary,select,input,[role=button],[role=tab],[role=switch]')){
    // A link within a sentence is as high as its line.
    if(e.matches('p a,li a'))continue
    e.scrollIntoView({block:'center'})
    const r=e.getBoundingClientRect(), x=r.left+Math.min(r.width/2,20), y=r.top+r.height/2
    const hit=(y:number)=>{const h=document.elementFromPoint(x,y);return !h||e.contains(h)||h.matches('label')&&h.contains(e)}
    if(r.height<27.5&&!(hit(y-13)&&hit(y+13)))note('press',e,`is ${Math.round(r.height)} px high`,(e as HTMLElement).innerText||e.getAttribute('aria-label')||'')
  }
  return out
}

test('the fleet map shows the system and the model of each computer, also in the smallest window',async({page})=>{
  await demo(page)
  await page.setViewportSize({width:1372,height:877})
  const map=page.getByRole('group',{name:/^Fleet map/})
  await expect(map.getByRole('button',{name:/^This computer,/})).toContainText('MacBook Pro, M5 Max')
  await expect(map.locator('[data-os=apple] img[data-brand=apple]')).toBeVisible()
  await expect(map.locator('[data-os=windows] img[data-brand=windows]')).toBeVisible()
  await expect(map.locator('[data-os=linux] img[data-brand=linux]')).toBeVisible()
  const box=await map.getByRole('button',{name:/^This computer,/}).boundingBox()
  expect(box?.height??0).toBeGreaterThanOrEqual(28)
  await page.setViewportSize({width:585,height:800})
  await expect(map.getByRole('button',{name:/^This computer,/})).toContainText('MacBook Pro, M5 Max')
})
