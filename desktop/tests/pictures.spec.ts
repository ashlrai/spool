// Draws the public pictures of parts of the app.
//   npx vite build && SPOOL_FACTORY=~/factory/pool.json npx playwright test pictures
// It reads that factory with the same command as the app, changes nothing in it, and writes docs/images.
// Each says whose factory it is and when. Look at them before you publish them: the names of accounts,
// computers and jobs are in them. What agents ask and answer is nobody else's business, so the inbox and
// the leader are always those of a made-up factory. Without SPOOL_FACTORY all are, as a test.
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import type { Page } from '@playwright/test'
import type { Snapshot } from '../src/types'
import { expect, home, test, visit } from './app'
import { calm, demo } from './demo'
import { several } from './waiting'

const factory=process.env.SPOOL_FACTORY, {snapshot}=calm
/** The made-up factory, with the question of an agent before anything else. */
const asks={...snapshot,inbox:{...snapshot.inbox!,entries:several.filter(e=>e.kind==='question').map(e=>({...e,since:snapshot.as_of-720}))}}
/** Each view, and how wide the window is, so that its text can be read where it is shown. */
const scenes={
  real:{loop:['.hero .loop',1600],spools:['.rack',1700],map:['.tpMap',1600]},
  made:{inbox:['.hero .inbox',1600],leader:['.leader .turn',1600]},
} as const

// The page itself may not read what it draws with.
test.use({bypassCSP:true,deviceScaleFactor:2})

for(const [scene,views] of Object.entries(scenes))test(`the pictures say all that the app shows, ${scene}`,async({page},info)=>{
  const real=scene==='real'&&factory&&JSON.parse(execFileSync(process.env.SPOOL||'spool',['--pool',factory,'status','--jobs','--since',String(Math.floor(Date.now()/1000)-86400),'--all-in'],
    {encoding:'utf8',maxBuffer:2**28})) as Snapshot
  const out=factory?'../docs/images':info.outputPath('pictures')
  const says=real?'The factory that builds Spool, '+new Date(real.as_of*1000).toLocaleDateString('en-US',{dateStyle:'long'}):'A made-up factory'
  mkdirSync(out,{recursive:true})
  await demo(page,{snapshot:real||asks,patch:{patch}},real?real.as_of:undefined)
  await home(page).waitFor()
  await page.addStyleTag({content:'*{transition:none!important}'})
  for(const [name,[part,width]] of Object.entries(views))for(const theme of ['light','dark']){
    await page.setViewportSize({width,height:2600})
    await page.evaluate(async theme=>{document.documentElement.dataset.theme=theme;await document.fonts.ready;await new Promise(requestAnimationFrame)},theme)
    expect(await page.locator(part).evaluate(part=>[...part.querySelectorAll('*')].filter(e=>getComputedStyle(e).textOverflow==='ellipsis'&&e.scrollWidth>e.clientWidth).map(e=>e.textContent)),'No text may be cut').toEqual([])
    const svg=await page.evaluate(draw,{part,says}), file=`${out}/${name}${theme==='dark'?'-dark':''}.svg`
    writeFileSync(file,svg)
    const words=(text:string)=>text.replace(/\s+/g,'')
    expect(words(svg.replace(/<style>.*?<\/style>|<[^>]+>/gs,'').replaceAll('&amp;','&').replaceAll('&lt;','<'))).toBe(words(await page.locator(part).innerText()+says))
    expect(svg,'No address and no folder may be in it').not.toMatch(/\w@\w+\.\w|\/(Users|home)\//)
    expect(svg).not.toMatch(/https?:(?!\/\/www\.w3\.org)|var\(--(?!at|x|w)/)
    await look(page,svg)
  }
  if(scene==='made')return pages(page,out)
  // What shows where somebody shares a link to the website.
  const still=(name:string,width:number,height:number)=>`<div style="overflow:hidden;width:${width}px;height:${height}px"><img style="display:block;width:100%" src="data:image/svg+xml;base64,${
    Buffer.from(readFileSync(`${out}/${name}.svg`,'utf8').replace('<style>','<style>.run{display:none!important}')).toString('base64')}"></div>`
  await page.setViewportSize({width:1280,height:640})
  await page.evaluate(html=>{delete document.documentElement.dataset.theme;document.body.innerHTML=html},`<div style="position:fixed;inset:0;padding:48px 56px;background:#fff;display:flex;flex-wrap:wrap;justify-content:space-between;align-content:space-between">
    <p style="margin:0;font:400 112px/.99 Spool;color:#171a3d">every tool<br>in one<br>loop</p>${still('loop',640,338)}${still('spools',1168,130)}</div>`)
  await page.screenshot({path:factory?'../site/og.png':`${out}/og.png`,scale:'css'})
})

/** Whole windows of the made-up factory. */
async function pages(page:Page,out:string){
  await page.setViewportSize({width:1440,height:900})
  const shoot=async(name:string)=>{
    await page.mouse.move(720,1)
    for(const theme of ['light','dark']){
      await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
      await page.screenshot({path:`${out}/${name}${theme==='dark'?'-dark':''}.webp`,type:'webp',quality:80,animations:'disabled'})
    }
  }
  for(const [name,view] of Object.entries({live:'Live',agents:'Everything',queue:'Queue',analytics:'Analytics'})){
    await visit(page,view);await page.waitForTimeout(500);await shoot(name)
  }
  await visit(page,'fix-the-rounding');await page.getByRole('dialog').getByRole('button',{name:'Patch',exact:true}).click()
  await expect(page.getByRole('dialog')).toContainText('totals.py');await shoot('changes')
}
const patch=`diff --git a/src/totals.py b/src/totals.py
--- a/src/totals.py
+++ b/src/totals.py
@@ -3,4 +3,4 @@ from decimal import Decimal
 def total(prices):
-    return sum(round(price, 2) for price in prices)
+    return round(sum(prices), 2)
`

/** A picture that a browser cannot read has no size. */
const look=(page:Page,svg:string)=>page.evaluate(async svg=>{const img=new Image();img.src=URL.createObjectURL(new Blob([svg],{type:'image/svg+xml'}));await img.decode()},svg)

/** Writes a part of the page down as one SVG that needs nothing else: its boxes, marks and texts where they are.
 * So it is sharp at any size, and what moves in the app moves in it. */
async function draw({part,says}:{part:string;says:string}):Promise<string>{
  const root=document.querySelector<HTMLElement>(part)!, all=root.getBoundingClientRect(), edge=2
  const ctx=Object.assign(document.createElement('canvas'),{width:1,height:1}).getContext('2d',{willReadFrequently:true})!
  const r=(n:number)=>+n.toFixed(2), X=(x:number)=>r(x-all.x+edge), Y=(y:number)=>r(y-all.y+edge)
  const safe=(text:string)=>text.replaceAll('&','&amp;').replaceAll('<','&lt;')
  const color=(css:string)=>{
    ctx.clearRect(0,0,1,1);ctx.fillStyle=css;ctx.fillRect(0,0,1,1)
    const [red,green,blue,alpha]=ctx.getImageData(0,0,1,1).data
    return alpha?'#'+[red,green,blue,...alpha<255?[alpha]:[]].map(n=>n.toString(16).padStart(2,'0')).join(''):'none'
  }
  const marks=new Map<string,string>(), night=document.documentElement.dataset.theme==='dark'

  /** A drawing of the app, with the look that its style sheets give it. */
  function copy(svg:SVGElement){
    const made=svg.cloneNode(true) as SVGElement, box=svg.getBoundingClientRect(), from=[svg,...svg.querySelectorAll('*')], to=[made,...made.querySelectorAll('*')]
    from.forEach((e,i)=>{
      const css=getComputedStyle(e), set=(name:string,value:string)=>to[i].setAttribute(name,value)
      for(const name of ['style','aria-hidden','focusable','class'])if(name!=='class'||!/tpLive|loop(Front|Back)|spoolThread/.test(e.getAttribute(name)??''))to[i].removeAttribute(name)
      if(!/^(svg|g|path|rect|circle|line|polyline|ellipse|polygon)$/.test(e.tagName))return
      for(const name of ['fill','stroke'])set(name,css.getPropertyValue(name)==='none'?'none':color(css.getPropertyValue(name)))
      if(css.stroke!=='none')for(const name of ['stroke-width','stroke-linecap','stroke-linejoin','stroke-dasharray','stroke-opacity'])set(name,css.getPropertyValue(name).replaceAll('px',''))
      if(e!==svg&&css.opacity!=='1')set('opacity',css.opacity)
    })
    for(const [name,value] of Object.entries({x:X(box.x),y:Y(box.y),width:r(box.width),height:r(box.height)}))made.setAttribute(name,String(value))
    // What moves in the app while agents work moves here too, along the same thread.
    for(const thread of made.querySelectorAll<SVGElement>('.tpLive,.loopFront,.loopBack')){
      const run=thread.cloneNode() as SVGElement
      run.setAttribute('class',thread.classList[0]+' run');run.setAttribute('stroke',night&&thread.matches('.loopFront')?'#fff':thread.matches('.tpLive')?color(getComputedStyle(root).getPropertyValue('--paper')):'#fff')
      run.removeAttribute('stroke-dasharray');thread.after(run)
    }
    for(const thread of made.querySelectorAll<SVGElement>('.spoolThread')){
      const wound=thread.firstElementChild!
      thread.setAttribute('style',`--x:${wound.getAttribute('x')}px;--w:${wound.getAttribute('width')}px`)
    }
    const turn=getComputedStyle(svg).transform, text=new XMLSerializer().serializeToString(made)
    return turn==='none'?text:`<g transform="rotate(${r(Math.atan2(new DOMMatrix(turn).b,new DOMMatrix(turn).a)*180/Math.PI)} ${X(box.x+box.width/2)} ${Y(box.y+box.height/2)})">${text}</g>`
  }
  /** The mark of a maker, once for all places that show it. */
  async function mark(img:HTMLImageElement){
    const name='mark-'+img.dataset.brand, box=img.getBoundingClientRect()
    if(!marks.has(name)){
      const svg=new DOMParser().parseFromString(await(await fetch(img.src)).text(),'image/svg+xml').documentElement
      svg.querySelector('title')?.remove()
      marks.set(name,`<symbol id="${name}" viewBox="${svg.getAttribute('viewBox')}"${[...svg.attributes].filter(a=>/^(fill|stroke)/.test(a.name)).map(a=>` ${a.name}="${a.value}"`).join('')}>${
        svg.innerHTML.replace(/(id="|url\(#|href="#)/g,'$1'+name+'-')}</symbol>`)
    }
    return `<use href="#${name}" x="${X(box.x)}" y="${Y(box.y)}" width="${r(box.width)}" height="${r(box.height)}"${night&&img.dataset.tone==='mono'?' filter="url(#white)"':''}/>`
  }
  function words(node:Text){
    const css=getComputedStyle(node.parentElement!), range=document.createRange(), text=node.data
    range.selectNodeContents(node)
    // A text on two lines is written word by word.
    const parts=range.getClientRects().length>1?/\S+/g:/\S(.*\S)?/g
    return [...text.matchAll(parts)].map(({index,0:said})=>{
      range.setStart(node,index);range.setEnd(node,index+said.length)
      const box=range.getBoundingClientRect()
      if(!box.width)return ''
      ctx.font=`${css.fontWeight} ${css.fontSize} ${css.fontFamily}`
      const {fontBoundingBoxAscent:up,fontBoundingBoxDescent:down}=ctx.measureText('x')
      return `<text x="${X(box.x)}" y="${Y(box.y+(box.height-up-down)/2+up)}" textLength="${r(box.width)}" font-size="${parseFloat(css.fontSize)}" font-weight="${css.fontWeight}" fill="${color(css.color)}"${css.letterSpacing==='normal'||css.letterSpacing==='0px'?'':` letter-spacing="${parseFloat(css.letterSpacing)}"`}${
        /^"?Spool/.test(css.fontFamily)?' font-family="Spool"':''}>${safe(said)}</text>`
    }).join('')
  }
  async function walk(e:Element):Promise<string>{
    const css=getComputedStyle(e), box=e.getBoundingClientRect()
    if(css.display==='none'||css.visibility==='hidden'||css.opacity==='0')return ''
    let made=''
    if(e instanceof SVGElement)made=copy(e)
    else if(e instanceof HTMLImageElement)made=await mark(e)
    // The system draws this one, so no style sheet says how it looks.
    else if(e instanceof HTMLInputElement)made=`<rect x="${X(box.x+.5)}" y="${Y(box.y+.5)}" width="${r(box.width-1)}" height="${r(box.height-1)}" rx="3" fill="none" stroke="${color(css.color)}"/>`
    else{
      const wide=parseFloat(css.borderTopWidth), low=parseFloat(css.borderBottomWidth), fill=color(css.backgroundColor), line=wide?color(css.borderTopColor):'none'
      if(fill!=='none'||line!=='none'){
        const round=css.borderTopLeftRadius.endsWith('%')?box.height/2:Math.min(parseFloat(css.borderTopLeftRadius),box.height/2)
        made+=`<rect x="${X(box.x+wide/2)}" y="${Y(box.y+wide/2)}" width="${r(box.width-wide)}" height="${r(box.height-wide)}" rx="${r(round)}" fill="${fill}"${line==='none'?'':` stroke="${line}" stroke-width="${wide}"${css.borderTopStyle==='dashed'?' stroke-dasharray="4 3"':''}`}/>`
      }else if(low)made+=`<path d="M${X(box.x)} ${Y(box.bottom-low/2)}H${X(box.right)}" stroke="${color(css.borderBottomColor)}" stroke-width="${low}"/>`
      for(const child of e.childNodes)made+=child instanceof Element?await walk(child):child instanceof Text?words(child):''
    }
    return css.opacity==='1'||!made?made:`<g opacity="${r(+css.opacity)}">${made}</g>`
  }
  const body=await walk(root), fonts=[...document.styleSheets].flatMap(sheet=>[...sheet.cssRules]).filter(rule=>rule instanceof CSSFontFaceRule)
    .map(rule=>rule.cssText).filter(css=>/data:/.test(css)&&(!/family:\s*"?Spool/.test(css)||body.includes('"Spool"'))).join('')
  const width=r(all.width+edge*2), height=r(all.height+edge*2+28)
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}" font-family="${safe(getComputedStyle(root).fontFamily).replaceAll('"',"'")}">
<style>${fonts}
.run{opacity:.5;stroke-dasharray:12 88;animation:run 2.4s linear infinite}
.loopFront.run,.loopBack.run{--at:0px;opacity:.22;stroke-dasharray:80 515;animation:round 12s linear infinite}
.loopBack.run{--at:374px}
.spoolThread rect{animation:wind 14s ease-in-out infinite}
@keyframes run{to{stroke-dashoffset:-100px}}
@keyframes round{from{stroke-dashoffset:var(--at)}to{stroke-dashoffset:calc(var(--at) - 595px)}}
@keyframes wind{0%,60%{x:var(--x);width:var(--w)}70%,74%{x:7px;width:46px}to{x:var(--x);width:var(--w)}}
@media(prefers-reduced-motion:reduce){.run{display:none}.spoolThread rect{animation:none}}</style>
<defs><filter id="white"><feColorMatrix values="0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 1 0"/></filter>${[...marks.values()].join('')}</defs>
${body}
<text x="${edge}" y="${height-6}" font-size="12" fill="${color(getComputedStyle(root).getPropertyValue('--soft'))}">${says}</text>
</svg>
`
}
