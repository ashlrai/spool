import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { Brand } from './brands'
import './tip.css'

// One at a time in the whole window. The first waits until the pointer rests, the
// next one comes at once. A finger has to stay as long as for a menu. Whoever goes
// to the tip itself has a moment to get there.
const REST=350,NEXT=600,HOLD=450,LEAVE=160,THREAD=10
const tips='[data-tip],[title],[data-title]',inTheWay='button,a,input,select,textarea,summary,'+tips

/** Puts a box beside an element, inside the window. */
export function beside(element:Element,box:HTMLElement){
  const {left,right,top}=element.getBoundingClientRect(),{offsetWidth:wide,offsetHeight:high}=box
  const x=right+10+wide<=innerWidth-8||left-10-wide<8?right+10:left-10-wide
  box.style.transform=`translate(${Math.round(x)}px,${Math.round(Math.max(8,Math.min(top-8,innerHeight-8-high)))}px)`
}

const rich=new Map<string,()=>ReactNode>()
let redraw=(_:string)=>{}
/** Opens the tip of something the keyboard has chosen without going there. */
export let tell=(_:Element)=>{}
/** For a tip that is more than words. Spread what it gives over what it explains. A `title` needs nothing at all. */
export function useTip(content:()=>ReactNode,off=false){
  const id=useId()
  useLayoutEffect(()=>{if(off)rich.delete(id);else rich.set(id,content);redraw(id)})
  useEffect(()=>()=>{rich.delete(id);redraw(id)},[id])
  return off?{}:{'data-tip':id}
}

// The system draws a box of its own for a title. So a title is put away while
// the pointer is over it. It still names what has no other name.
const away=new Set<Element>()
const watch=new MutationObserver(all=>all.forEach(({target})=>{if(away.has(target as Element)&&(target as Element).hasAttribute('title'))put(target as Element)}))
function put(e:Element){
  const says=e.getAttribute('title')!
  if(e.hasAttribute('data-named')||!e.matches('[aria-label],[aria-labelledby]')&&!e.textContent?.trim()){e.setAttribute('data-named','');e.setAttribute('aria-label',says)}
  e.setAttribute('data-title',says);e.removeAttribute('title')
  if(!away.has(e)){away.add(e);watch.observe(e,{attributes:true,attributeFilter:['title']})}
  redraw('')
}
function back(e:Element){
  away.delete(e)
  if(e.hasAttribute('data-named')){e.removeAttribute('aria-label');e.removeAttribute('data-named')}
  if(!e.hasAttribute('title'))e.setAttribute('title',e.getAttribute('data-title')!)
  e.removeAttribute('data-title')
}
const cut=(e:Element)=>e.scrollWidth>e.clientWidth+1&&getComputedStyle(e).textOverflow==='ellipsis'
  ||e.scrollHeight>e.clientHeight+1&&Number(getComputedStyle(e).webkitLineClamp)>0
const plain=(s:string|null|undefined)=>s?.replace(/\s+/g,' ').trim()??''
/** Whether each line of a text can be read there. What is hidden cannot. */
const reads=(e:HTMLElement,text:string)=>{const there=plain(e.innerText??e.textContent);return text.split('\n').every(line=>there.includes(plain(line)))}
const says=(e:Element)=>e.getAttribute('data-title')??e.getAttribute('title')??''

/** What has something to say at this place. Words that are cut off count, and a title that only repeats what can be read does not. */
function find(target:EventTarget|null,x?:number,y?:number):Element|null{
  if(!(target instanceof Element))return null
  // A button that is off hears nothing in WebKit, so it lets the pointer through to what is around it.
  const off=x===undefined?undefined:[...target.children].find(e=>{
    const r=e.matches(':disabled')&&e.getBoundingClientRect()
    return r&&x>=r.left&&x<=r.right&&y!>=r.top&&y!<=r.bottom})
  // A rich tip on the way up wins, even when a child is cut and would otherwise speak.
  for(let e:Element|null=off??target;e;e=e.parentElement)if(e.hasAttribute('data-tip'))return e
  for(let e:Element|null=off??target,n=0;e;e=e.parentElement,n++){
    const text=says(e)
    if(text&&(e.hasAttribute('aria-keyshortcuts')||!reads(e.closest<HTMLElement>('tr,li,button')??e as HTMLElement,text)||cut(e)||[...e.querySelectorAll('*')].some(cut)))return e
    if(!text&&n<3&&cut(e)&&plain(e.textContent))return e
  }
  return null
}

/** The words of a title: its first line, what else it says, a bar for what is left, and the key that does the same. */
function Words({at}:{at:Element}){
  const text=says(at)||plain(at.textContent),read=!!plain(at.textContent)
  const mark=read?null:at.querySelector<HTMLElement>('img[data-brand]')?.dataset.brand
  let [name,...facts]=text.split('\n').filter(Boolean)
  // A mark alone says who it is, and then how it stands.
  if(mark&&name.includes(', ')){const i=name.indexOf(', ');facts=[name.slice(i+2),...facts];name=name.slice(0,i)}
  const left=/(\d+(?:\.\d+)?)% left/.exec(text),thread=mark??at.closest('[data-thread]')?.getAttribute('data-thread'),key=at.getAttribute('aria-keyshortcuts')
  return <>{mark&&<Brand id={mark} size={20}/>}<div>
    <p className={facts.length?'tipName':undefined}>{name}{key&&<kbd>{key.replace('Meta+','⌘').replace('Control+','Ctrl ')}</kbd>}</p>
    {facts.map((fact,i)=><p key={i} className="tipFact">{fact}</p>)}
    {left&&<i className="tipBar" data-thread={thread??''}><i style={{width:left[1]+'%'}}/></i>}</div></>
}

type Shown={at:Element;id:string|null;x?:number;glide:boolean}
/** Draws every tip of the window. There is one of it. */
export function Tips(){
  const [shown,setShown]=useState<Shown|null>(null),[,again]=useState(0),id=useId()
  const box=useRef<HTMLDivElement>(null),now=useRef<Shown|null>(null)
  now.current=shown
  useEffect(()=>{
    let timer=0,closed=-NEXT,pointed:Element|null=null,held=false,tabbed=-NEXT,described:Element|null=null,was='',stays=false,inTip=false
    const hide=()=>{
      clearTimeout(timer);pointed=null;inTip=false
      if(now.current){closed=performance.now();setShown(null)}
      described?.removeAttribute('aria-describedby');described=null
    }
    const show=(at:Element,wait:number,x?:number)=>{
      clearTimeout(timer);pointed=at
      timer=window.setTimeout(()=>{
        if(!at.isConnected)return hide()
        const glide=!!now.current&&now.current.at.closest('dialog')===at.closest('dialog')
        described?.removeAttribute('aria-describedby');described=null
        if(!at.hasAttribute('aria-describedby')&&plain(at.getAttribute('aria-label')??at.textContent)!==plain(says(at))){described=at;at.setAttribute('aria-describedby',id)}
        setShown({at,id:at.getAttribute('data-tip'),x,glide})
      },wait)
    }
    const soon=()=>now.current||performance.now()-closed<NEXT
    const over=(e:PointerEvent)=>{
      if(e.pointerType==='touch')return
      const target=e.target as Element
      if(box.current?.contains(target)){
        // The text can take the focus away from its trigger while being copied.
        clearTimeout(timer);pointed=null;inTip=true;return
      }
      const leftTip=inTip;inTip=false
      for(const old of away)if(!old.contains(target))back(old)
      for(let t:Element|null=target.closest?.('[title]')??null;t;t=t.parentElement?.closest('[title]')??null)put(t)
      // The page changed under a pointer that rests, as after a press. That asks for nothing yet.
      if(stays=was===e.clientX+','+e.clientY){if(!target.contains(pointed)&&!pointed?.contains(target))hide();return}
      const at=find(target,e.clientX,e.clientY)
      if(at&&at===pointed){if(now.current?.at===at)clearTimeout(timer)}
      // A short wait, so that a way across others to the tip itself does not change it.
      else if(at)show(at,soon()?60:REST,e.clientX)
      else if(pointed||leftTip){pointed=null;clearTimeout(timer);if(now.current)timer=window.setTimeout(hide,LEAVE)}
    }
    // What is off says nothing itself, so its place is looked up on the way.
    const move=(e:PointerEvent)=>{
      const first=stays&&was!==e.clientX+','+e.clientY
      if(first)was=''
      if(first||(e.target as Element).querySelector?.(':scope>:disabled'))over(e)
      was=e.clientX+','+e.clientY
    }
    const down=(e:PointerEvent)=>{
      held=false;was=e.clientX+','+e.clientY
      if(box.current?.contains(e.target as Node))return
      const at=pointed;hide();pointed=at
      const on=e.pointerType==='touch'&&find(e.target)
      if(on)timer=window.setTimeout(()=>{held=true;show(on,0)},HOLD)
    }
    const all:[string,(e:never)=>void][]=[['pointerover',over],['pointermove',move],['pointerdown',down],
      ['pointerup',(e:PointerEvent)=>{if(e.pointerType==='touch'&&!held)clearTimeout(timer)}],['pointercancel',()=>clearTimeout(timer)],
      // The press that opened it is not a click on what is below.
      ['click',(e:MouseEvent)=>{if(held){e.preventDefault();e.stopPropagation();held=false}}],
      ['pointerout',(e:PointerEvent)=>{if(!e.relatedTarget&&e.pointerType!=='touch'){hide();away.forEach(back)}}],
      ['focusin',(e:FocusEvent)=>{
        const at=(e.target as Element).closest(tips)
        if(at&&(at.hasAttribute('data-tip')?at.matches(':focus-visible'):at===e.target&&performance.now()-tabbed<120))show(at,at.hasAttribute('data-tip')||soon()?0:REST)}],
      ['focusout',(e:FocusEvent)=>{if((e.target as Element).contains(pointed))hide()}],
      ['keydown',(e:KeyboardEvent)=>{
        if(/^(Tab|Arrow|Home|End)/.test(e.key))tabbed=performance.now()
        else if(e.key==='Escape'){if(now.current?.id)e.stopPropagation();hide()}
        else if(!e.metaKey&&!e.ctrlKey&&!e.altKey&&!e.shiftKey){
          // Read a long account without moving focus off its row.
          const page=e.key==='PageDown'?1:e.key==='PageUp'?-1:0
          const body=page&&now.current?.at===e.target?box.current?.querySelector<HTMLElement>('.poolTip'):null
          if(body&&body.scrollHeight>body.clientHeight){e.preventDefault();body.scrollBy(0,page*body.clientHeight*.9)}
          else hide()
        }}],
      ['blur',(e:Event)=>{if(e.target===window)hide()}],['resize',()=>again(n=>n+1)],['scroll',()=>{if(now.current)again(n=>n+1)}]]
    redraw=of=>{if(now.current&&(of===(now.current.id??'')||!now.current.at.isConnected)){if(of&&!rich.has(of))hide();else again(n=>n+1)}}
    tell=at=>show(at,0)
    all.forEach(([name,run])=>window.addEventListener(name,run as EventListener,true))
    return()=>{all.forEach(([name,run])=>window.removeEventListener(name,run as EventListener,true));hide();away.forEach(back);redraw=()=>{}}
  },[id])
  // What it explains can grow and move, so it is put in place each time.
  useLayoutEffect(()=>{if(shown&&box.current&&!settle(shown,box.current))setShown(null)})
  if(!shown)return null
  // A dialog lies above the page, and so does what explains something in it.
  return createPortal(<div className={'tip'+(shown.glide?' glide':'')} ref={box}><i className="tipThread"/>
    <div className="tipBody" role="tooltip" id={id} key={shown.id??says(shown.at)}>{shown.id?rich.get(shown.id)?.():<Words at={shown.at}/>}</div></div>,shown.at.closest('dialog')??document.body)
}

let last:Element|null=null
/** Finds the side with room where it covers nothing to press, and hangs it there. */
function settle({at,id,x}:Shown,box:HTMLElement){
  const r=at.getBoundingClientRect(),body=box.lastElementChild as HTMLElement
  if(!at.isConnected||r.bottom<0||r.top>innerHeight||!r.width)return false
  const within=(v:number,room:number,size:number)=>Math.max(8,Math.min(v,room-8-size))
  // Something long, as a row, is explained where the pointer is.
  const cx=x!==undefined&&r.width>200?Math.max(r.left+12,Math.min(x,r.right-12)):r.left+Math.min(r.width/2,100),cy=r.top+r.height/2
  // Resource rows share one narrow rail. A card over it can hide the next
  // row between the sampled points, even when there is room outside the rail.
  const rail=id&&at.matches('.rail .pool .account')?at.closest('.rail')?.getBoundingClientRect():undefined
  const railRight=rail?Math.max(r.right,rail.right)+THREAD:null
  // Wrap the account beside its rail before measuring, leaving the border and the window inset.
  if(railRight!==null){
    body.classList.add('poolTip')
    body.style.setProperty('--pool-room',Math.floor(innerWidth-railRight-8-2)+'px')
    body.classList.remove('compact')
    if(body.scrollHeight>body.clientHeight)body.classList.add('compact')
  }
  const w=body.offsetWidth+2,h=body.offsetHeight+2
  const railFits=railRight!==null&&railRight+w<=innerWidth-8&&h<=innerHeight-16
  const right=railFits?railRight:r.right+THREAD
  const places={below:[within(cx-w/2,innerWidth,w),r.bottom+THREAD],above:[within(cx-w/2,innerWidth,w),r.top-THREAD-h],
    right:[right,within(id?r.top-8:cy-h/2,innerHeight,h)],left:[r.left-THREAD-w,within(id?r.top-8:cy-h/2,innerHeight,h)]}
  // What is small has its neighbors at its sides.
  const sides=(id||at.closest('.rail')&&r.width>100?['right','left','below','above']:['below','above','right','left']) as (keyof typeof places)[]
  const fits=sides.filter(s=>{const [l,t]=places[s];return l>=8&&t>=8&&l+w<=innerWidth-8&&t+h<=innerHeight-8})
  const covers=(s:keyof typeof places)=>{
    const [l,t]=places[s]
    return [.04,.27,.5,.73,.96].flatMap(u=>[.1,.5,.9].filter(v=>document.elementsFromPoint(l+w*u,t+h*v).some(e=>{const on=!box.contains(e)&&e.closest(inTheWay);return on&&!on.contains(at)}))).length
  }
  const free=fits.map(s=>[covers(s),s] as const).reduce<readonly [number,keyof typeof places]|null>((a,b)=>a&&a[0]<=b[0]?a:b,null)?.[1]
  const before=box.dataset.side as keyof typeof places,side=railFits&&fits.includes('right')?'right':last===at&&fits.includes(before)?before:free??sides[0]
  last=at
  // Its words can be copied, but never at the cost of a button that it has to cover.
  box.classList.toggle('over',covers(side)>0)
  const [l,t]=places[side].map(Math.round),flat=side==='below'||side==='above'
  Object.assign(box.style,{width:w+'px',height:h+'px',transform:`translate(${l}px,${t}px)`})
  box.style.setProperty('--at',Math.round(flat?Math.max(14,Math.min(cx-l,w-14)):Math.max(14,Math.min(cy-t,h-14)))+'px')
  box.dataset.side=side
  return true
}
