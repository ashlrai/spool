import { ArrowUpRight } from 'lucide-react'
import { Brand } from './brands'
import type { MoreOffer } from './types'
import { Detail, Dot, Modal } from './ui'
import type { App } from './useSpool'
import './resources.css'

/** The list names days, so they are the same everywhere. */
const day=(at:number)=>new Date(at*1000).toLocaleDateString([],{month:'short',day:'numeric',year:'numeric',timeZone:'UTC'})
/** Why nobody should count on it yet. */
const doubt=(o:MoreOffer)=>o.gone.length?'Page has changed':o.old?'Not read lately':''

/** What the makers of the connected accounts give on top. */
export function MoreOffers({app,rows}:{app:App;rows:MoreOffer[]}){
  return <div className="rsList offers">{[...new Set(rows.map(o=>o.part))].map(part=><section key={part} className="rsGroup rsVault" aria-label={part}>
    <header><h2>{part}</h2></header>
    <ul>{rows.filter(o=>o.part===part).map(o=>{
      const open=()=>app.open({type:'offer',offer:o}),why=doubt(o)
      return <li key={o.name} className="rsRow" onClick={e=>{if(!(e.target as Element).closest('button'))open()}}>
        <span className="rsWho"><Brand id={o.from==='Cognition'?'devin':o.from} size={20}/>
          <span><button className="rsName" title={o.name} onClick={open}>{o.name}</button><small title={o.for}>{o.for}</small></span></span>
        <span className="rsWhat"><span title={o.get}><span>{o.get}</span></span><small title={o.give}>You give: {o.give}</small></span>
        <span className="rsState">{why?<span className="status warn"><Dot tone="warn"/>{why}</span>:o.until&&<span>Ends {day(o.until)}</span>}</span></li>
    })}</ul>
  </section>)}</div>
}

/** All of one offer, and the way to it. Claiming it is up to the person. */
export function OfferSheet({app,offer:o}:{app:App;offer:MoreOffer}){
  return <Modal app={app} own title={o.name}>
    <div className="body">
      {doubt(o)&&<p>{o.gone.length?'The page no longer shows '+o.gone.join(', ')+'.':'Nobody has read the page since '+day(o.read_at)+'.'} Look there before you count on it.</p>}
      <Detail label="For">{o.for}</Detail>
      <Detail label="You get">{o.get}</Detail>
      <Detail label="You give">{o.give}</Detail>
      {o.until&&<Detail label="Ends">{day(o.until)}</Detail>}
      <Detail label="Page read">{day(o.read_at)}</Detail>
      <p>You claim it at {o.from}. Spool does not do that for you.</p>
    </div>
    <div className="modalActions"><button type="button" className="btn" onClick={app.close}>Close</button>
      <button type="button" className="btn primary" disabled={app.pendingOp} onClick={()=>void app.perform(()=>app.call({op:'openOffer',name:o.name}))}>Open its page<ArrowUpRight size={14}/></button></div>
  </Modal>
}
