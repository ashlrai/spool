import { createContext, createElement, memo, useContext, useMemo, useRef, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { BookOpen, Check, Copy, Link2, Square, SquareCheckBig } from 'lucide-react'
import { inline, parse, plain, webLink, type Block, type Inline } from './markdown.mjs'
import { IconButton, Modal } from './ui'
import type { App } from './useSpool'
import './markdown.css'

// The text stays drawn while the app updates around it. Only buttons follow.
const Clipboard=createContext<{copied:string;copy:(text:string)=>void}>({copied:'',copy:()=>{}})

/** The app opens no browser. A web address is copied, like every other link. */
function Link({to,children}:{to:string;children:ReactNode}){
  const {copied,copy}=useContext(Clipboard)
  const url=webLink(to)
  if(!url)return <span className="mdPath" title={to}>{children}</span>
  return <a role="button" tabIndex={0} title={'Copy '+url} onClick={()=>copy(url)}
    onKeyDown={e=>{if(e.key==='Enter'||e.key===' '){e.preventDefault();copy(url)}}}>
    {children}{copied===url?<Check size={12}/>:<Link2 size={12}/>}</a>
}
function Code({info,text}:{info:string;text:string}){
  const {copied,copy}=useContext(Clipboard)
  return <figure><figcaption><span>{info||'Text'}</span>
    <IconButton icon={copied===text?Check:Copy} text={copied===text?'Copied':'Copy code'} run={()=>copy(text)}/></figcaption>
    <pre tabIndex={0}><code>{text}</code></pre></figure>
}
const words=(nodes:Inline[]):ReactNode=>nodes.map((n,i)=>typeof n==='string'?n:n.type==='break'?<br key={i}/>:
  n.type==='code'?<code key={i}>{n.text}</code>:n.type==='link'?<Link key={i} to={n.to}>{words(n.children)}</Link>:
  createElement(n.type,{key:i},words(n.children)))

function draw(b:Block,i:number):ReactNode{
  switch(b.type){
    case 'rule':return <hr key={i}/>
    case 'paragraph':return <p key={i}>{words(b.text)}</p>
    case 'code':return <Code key={i} info={b.info} text={b.text}/>
    case 'quote':return <blockquote key={i}>{b.blocks.map(draw)}</blockquote>
    // The dialog or panel around the text already has a level two heading.
    case 'heading':return createElement('h'+Math.min(6,b.level+2),{key:i,tabIndex:-1},words(b.text))
    case 'list':return createElement(b.start===null?'ul':'ol',{key:i,start:b.start??undefined},b.items.map((item,n)=>
      <li key={n} className={item.done===null?undefined:'mdTask'}>
        {item.done!==null&&(item.done?<SquareCheckBig size={15} role="img" aria-label="Done"/>:<Square size={15} role="img" aria-label="To do"/>)}
        {item.blocks.map(draw)}</li>))
    case 'table':{
      const row=(cells:Inline[][],Cell:'th'|'td')=>cells.map((c,n)=><Cell key={n} style={{textAlign:b.align[n]}}>{words(c)}</Cell>)
      return <div className="tableWrap" key={i} role="region" aria-label="Table" tabIndex={0}><table>
        <thead><tr>{row(b.rows[0],'th')}</tr></thead>
        <tbody>{b.rows.slice(1).map((r,n)=><tr key={n}>{row(r,'td')}</tr>)}</tbody></table></div>
    }
  }
}
const Blocks=memo(({blocks}:{blocks:Block[]})=>blocks.map(draw))
const headings=(blocks:Block[])=>blocks.flatMap(b=>b.type==='heading'?[b]:[])

function Page({app,children,phrase=false}:{app:App;children:ReactNode;phrase?:boolean}){
  const [copied,setCopied]=useState('')
  const copy=async(text:string)=>{if(await app.copy(text))setCopied(text)}
  return <Clipboard.Provider value={{copied,copy}}>{phrase?<span className="md">{children}</span>:
    <div className="md">{children}<span className="mdSaid" role="status">{copied&&'Copied'}</span></div>}</Clipboard.Provider>
}

function ReadingView({app,text,title,close}:{app:App;text:string;title:string;close:()=>void}){
  const blocks=useMemo(()=>parse(text),[text])
  const outline=headings(blocks)
  const top=Math.min(...outline.map(h=>h.level))
  const page=useRef<HTMLDivElement>(null)
  const jumped=useRef(false)
  const [here,setHere]=useState(0)
  const [copied,setCopied]=useState(false)
  const marks=()=>[...page.current!.querySelectorAll<HTMLElement>('.md>:is(h3,h4,h5,h6)')]
  function go(n:number){
    const mark=marks()[n]
    jumped.current=true;setHere(n);mark.scrollIntoView();mark.focus({preventScroll:true})
  }
  // The line slides from the top of the page to its end, so the last short
  // sections get their turn as well.
  function follow(){
    if(jumped.current){jumped.current=false;return}
    const box=page.current!, line=box.getBoundingClientRect().top+40+(box.clientHeight-40)*box.scrollTop/(box.scrollHeight-box.clientHeight)
    setHere(Math.max(0,marks().filter(m=>m.getBoundingClientRect().top<=line).length-1))
  }
  // Drawn outside the panel or form that opened it.
  return createPortal(<Modal app={app} own title={title} close={close}>
    <div className="body reading" ref={page} tabIndex={0} data-focus role="document" aria-label={title} onScroll={outline.length>3?follow:undefined}>
      {outline.length>3&&<nav aria-label="Outline">{outline.map((h,n)=><button type="button" key={n} style={{paddingLeft:10+12*(h.level-top)}}
        aria-current={n===here||undefined} onClick={()=>go(n)}>{plain(h.text)}</button>)}</nav>}
      <Page app={app}><Blocks blocks={blocks}/></Page>
    </div>
    <div className="modalActions"><button type="button" className="btn" onClick={async()=>setCopied(await app.copy(text))}><Copy size={14}/>{copied?'Copied':'Copy Markdown'}</button>
      <button type="button" className="btn primary" onClick={close}>Done</button></div>
  </Modal>,document.body)
}
export function ReadButton({app,text,title}:{app:App;text:string;title:string}){
  const [open,setOpen]=useState(false)
  return <><button type="button" className="link" aria-haspopup="dialog" onClick={()=>setOpen(true)}><BookOpen size={14}/>Open reading view</button>
    {open&&<ReadingView app={app} text={text} title={title} close={()=>setOpen(false)}/>}</>
}

/** Shows what an agent wrote. A long text also gets a page of its own. */
export function Markdown({app,text,title}:{app:App;text:string;title:string}){
  const blocks=useMemo(()=>parse(text),[text])
  return <><Page app={app}><Blocks blocks={blocks}/></Page>
    {(text.length>1500||headings(blocks).length>3)&&<ReadButton app={app} text={text} title={title}/>}</>
}
/** The same for one line inside a heading or a sentence. */
export function Phrase({app,text}:{app:App;text:string}){
  return <Page app={app} phrase>{words(inline(text))}</Page>
}
