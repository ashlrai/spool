import { ChevronRight } from 'lucide-react'
import { ms } from './model'
import { JobName, useMore } from './ui'
import './way.css'

type Part = {part:string; what:string; share_bps:number; mean_ms:number; slowest:{job:string; ms:number}[]}
export type WayReport = {says:string; does?:string; from:string; longest:string; parts:Part[]}
export type PlacesReport = {says:string}

const capital=(text:string)=>text[0].toUpperCase()+text.slice(1)
const share=(part:Part)=>part.share_bps<100?'<1%':Math.round(part.share_bps/100)+'%'

/** How long a change takes, what of it takes longest, and what is done about it. */
export function Way({way,places,onJob}:{way:WayReport|null|undefined; places:PlacesReport|null|undefined; onJob:(job:string)=>void}){
  const [shown,more]=useMore(4)
  if(!way)return null
  const longest=[...way.parts].sort((a,b)=>b.mean_ms-a.mean_ms)
  return <section className="way" aria-labelledby="way">
    <h2 id="way">{way.says}</h2>
    {way.does&&<p>{way.does}</p>}
    {/* In the order of the way. Only the longest has a color, so it is what one sees. */}
    <div className="wayBar" role="img" aria-label={way.parts.map(p=>capital(p.what)+' '+ms(p.mean_ms)).join('. ')}>
      {way.parts.map(p=><i key={p.part} className={p.part===way.longest?'wayMost':undefined} title={capital(p.what)+' '+ms(p.mean_ms)+', '+share(p)} style={{flexGrow:p.mean_ms}}/>)}
    </div>
    <div className="wayParts">{longest.slice(0,shown).map(p=><details key={p.part}>
      <summary><ChevronRight size={14}/><b>{capital(p.what)}</b><span>{share(p)}</span><time>{ms(p.mean_ms)}</time></summary>
      <ul aria-label="Waited longest">{p.slowest.map(one=><li key={one.job}>
        <button type="button" className="link" title={one.job} onClick={()=>onJob(one.job)}><JobName id={one.job}/></button><time>{ms(one.ms)}</time></li>)}</ul>
    </details>)}</div>
    {more(longest.length)}
    <p className="caption">{way.from}.{places&&' '+places.says}</p>
  </section>
}
