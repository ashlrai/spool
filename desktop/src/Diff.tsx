import { useId, useMemo, useState, type KeyboardEvent, type Ref } from 'react'
import { plain } from './model'
import { patchTone } from './ui'
import type { LineNote } from './types'

const SHOWN=4000
export type Place=Omit<LineNote,'text'>
export const placeName=(p:Place)=>p.file+', '+(p.side==='old'?'old line ':'line ')+p.first
export const samePlace=(a:Place,b?:Place)=>a.file===b?.file&&a.side===b.side&&a.first===b.first

/** Where each line of a Git diff is. A head has no place, and neither has a file
    whose name Git had to put in quotes. */
function places(lines:string[]){
  let file='',head=true,was=0,now=0
  return lines.map((line):Place|undefined=>{
    const at=/^@@ -(\d+)\S* \+(\d+)/.exec(line)
    if(line.startsWith('diff ')){file='';head=true}
    else if(at){head=false;was=Number(at[1]);now=Number(at[2])}
    // A removed line can look like the name of a file, but only below a head.
    else if(head)file=/^(?:---|\+\+\+) [ab]\/([^\t]+)/.exec(line)?.[1]??file
    else if(file&&/^[ +-]/.test(line)){
      const side=line[0]==='-'?'old':'new',first=side==='old'?was:now
      if(line[0]!=='+')was++
      if(line[0]!=='-')now++
      return {file,side,first,last:first}
    }
  })
}

/** `pick` gets the line that was pressed, also with the arrow keys and Enter. */
export function Diff({patch,marked=[],pick,ref}:{patch:string;marked?:Place[];pick?:(p:Place)=>void;ref?:Ref<HTMLDivElement>}){
  const id=useId()
  const [at,setAt]=useState<number>()
  const lines=useMemo(()=>plain(patch).split('\n'),[patch])
  const where=useMemo(()=>pick?places(patch.split('\n')).slice(0,SHOWN):[],[patch,!pick])
  function key(e:KeyboardEvent){
    if(e.key==='Enter'||e.key===' '){
      e.preventDefault()
      if(at!==undefined)pick!(where[at]!)
      return
    }
    const rows=where.flatMap((p,i)=>p?[i]:[]),now=at===undefined?-1:rows.indexOf(at),last=rows.length-1
    const next={ArrowDown:now+1,ArrowUp:now-1,PageDown:now+20,PageUp:now-20,Home:0,End:last}[e.key]
    if(next===undefined||last<0)return
    e.preventDefault()
    const row=rows[Math.min(last,Math.max(0,next))]
    document.getElementById(id+row)!.scrollIntoView({block:'nearest'})
    setAt(row)
  }
  return <div ref={ref} className="diff" role={pick?'listbox':'region'} aria-label="Verified Git patch" tabIndex={0}
    aria-activedescendant={at===undefined?undefined:id+at} onKeyDown={pick&&key}>
    <pre>{lines.slice(0,SHOWN).map((line,i)=>{
      const place=where[i],tone=patchTone(line)
      if(!place)return <div key={i} className={tone}>{line||' '}</div>
      const on=marked.some(p=>samePlace(p,place))
      return <div key={i} id={id+i} role="option" aria-selected={on} aria-label={placeName(place)+': '+line}
        className={[tone,on&&'marked',at===i&&'at'].filter(Boolean).join(' ')}
        // Who drags over text wants to copy it.
        onClick={()=>{if(getSelection()?.type!=='Range'){setAt(i);pick!(place)}}}>{line}</div>
    })}</pre>
    {lines.length>SHOWN&&<p className="caption">Showing 4,000 lines. Save the patch for the complete diff.</p>}
  </div>
}
