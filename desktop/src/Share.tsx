import { useState } from 'react'
import { Brand } from './brands'
import type { MayUse, Snapshot } from './types'
import type { App } from './useSpool'

/** How much of a plan Spool may use, in as few words as it takes. */
export const amount=(use?:MayUse)=>use?.how==='share'?'Up to '+use.percent+'%':use?.how==='leftover'?'Only leftovers':'Everything'

/** Which part of every limit. What stays with the person is said too, because either number could be meant. */
export function Percent({value,label,disabled,onChange}:{value:number;label:string;disabled?:boolean;onChange:(percent:number)=>void}){
  const [text,setText]=useState(''+value),percent=Math.round(+text)
  const save=()=>percent>=1&&percent<=99?percent!==value&&onChange(percent):setText(''+value)
  return <form className="percent" onSubmit={e=>{e.preventDefault();save()}}>
    <label>Up to <input aria-label={label} inputMode="numeric" value={text} disabled={disabled} onChange={e=>setText(e.target.value.replace(/\D/g,'').slice(0,2))} onBlur={save}/>%</label>
    <span>The last {100-value}% stays yours.</span></form>
}

/** One choice for every account, which is that of the whole pool until it gets its own. */
export function Shares({app,s}:{app:App;s:Snapshot}){
  const accounts=(s.accounts??[]).filter(a=>a.may_use&&a.workers.length)
  if(!accounts.length)return null
  return <section><div className="sectionHead"><h2>How much Spool may use</h2></div>
    <div className="shares">{accounts.map(a=>{
      const use=a.may_use!,set=(how:string)=>app.mayUse(a.groups,how)
      return <div key={a.id}><Brand id={a.mark??'local'} size={20}/><b>{a.name}</b>
        <select aria-label={'How much of '+a.name+' Spool may use'} value={use.own?use.how:'pool'} onChange={e=>set(e.target.value==='share'?'80':e.target.value)}>
          <option value="pool">{use.own?'Like the pool':'Like the pool: '+amount(use).toLowerCase()}</option>
          <option value="all">Everything</option>
          <option value="share">Up to a share</option>
          <option value="leftover">Only leftovers</option>
        </select>
        {use.own&&use.how==='share'?<Percent key={use.percent} value={use.percent!} label={'Percent of '+a.name} onChange={percent=>set(''+percent)}/>:
          <span>{use.how==='share'?'The last '+(100-use.percent!)+'% stays yours.':use.how==='leftover'?use.lost_until?'Something would be lost, so it is in use.':'Spool knows of nothing that would be lost.':''}</span>}
      </div>})}</div>
    <p className="caption">Leftovers are what would be lost when a plan starts over. Spool takes them only while nobody else seems to need them. The choice for the whole pool is in the mode at the bottom left.</p></section>
}
