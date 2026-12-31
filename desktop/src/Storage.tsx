import { useState } from 'react'
import { AlertCircle, BrushCleaning, LoaderCircle, ScanSearch } from 'lucide-react'
import { absolute, elapsed, formatNum } from './model'
import { hostName } from './names'
import { Host } from './ui'
import type { App } from './useSpool'

type Kind='checks'|'caches'|'work'|'kept'|'leftovers'
type Found={items:number;bytes:number;removable:number;freed:number}
type Look={observed_at:number;complete:boolean;busy:boolean;kinds:Partial<Record<Kind,Found>>;refused:Record<string,string>}
type Model={name:string;keeper:string;bytes:number;memory_bytes:number|null;used_at:number|null;used_by:string[];removal:string}
type Machine={leftovers:boolean;look:Look|null;models?:Model[];grew?:Partial<Record<Kind,number>>;since?:number|null}
// The words of `spool storage`.
const kinds:[Kind,string][]=[['checks','Builds kept by spool check'],['caches','Folders tagged as a cache'],
  ['work','Work folders of programs'],['kept','Jobs and runs of this factory'],['leftovers','What others left in the temp folder']]

const number=new Intl.NumberFormat(undefined,{maximumFractionDigits:1})
export function bytes(value:number|null|undefined){
  if(value==null)return '—'
  const units=['B','KiB','MiB','GiB','TiB','PiB']
  let i=0
  while(value>=1024&&i<units.length-1){value/=1024;i++}
  return number.format(value)+' '+units[i]
}

function Kept({host,row,now,busy,disabled,free}:{host:string;row:Machine;now:number;busy:boolean;disabled:boolean;free:()=>void}){
  const {look,grew={},since}=row
  if(!look)return <div className="storageMachine"><Host name={host==='local'?null:host}/>
    <p className="caption warn">Could not be read. Check the connection and Python there.</p></div>
  const rows=kinds.flatMap(([id,label])=>{const found=look.kinds[id];return found&&found.bytes>=1e6?[{id,label,...found}]:[]})
  const freed=rows.reduce((n,r)=>n+r.freed,0)
  const more=rows.reduce((n,r)=>n+(r.id==='leftovers'&&!row.leftovers?0:r.removable-r.freed),0)
  const notes=Object.entries(look.refused).map(([root,why])=>'Not searched: '+root+' '+why+'.')
  if(look.busy)notes.push('Another cleaning is at work, so this one removed nothing.')
  else if(!look.complete)notes.push('There was not enough time to look at everything.')
  const kept=rows.find(r=>r.id==='kept')
  if(kept)notes.push('Spool keeps the '+formatNum(kept.items)+' jobs and runs of this factory in .spool on purpose, and nothing removes them.')
  if(!row.leftovers&&rows.some(r=>r.id==='leftovers'))
    notes.push('What others left stays until the pool file has "storage": {"'+host+'": {"leftovers": true}}.')
  return <div className="storageMachine">
    <div className="between">
      <div><Host name={host==='local'?null:host}/>
        <small title={absolute(look.observed_at)}>{freed>0?bytes(freed)+' freed':'Measured'} {elapsed(look.observed_at,now).toLowerCase()}</small></div>
      {more>0&&<button className="btn" disabled={disabled} onClick={free}>
        {busy?<LoaderCircle size={16} className="spin"/>:<BrushCleaning size={16}/>}{busy?'Freeing…':'Free '+bytes(more)}</button>}
    </div>
    {rows.length>0&&<table aria-label={'Storage of '+hostName(host)}>
      <thead><tr><th>What</th><th>Size</th><th>Can go</th><th title={absolute(since??null)}>{since&&'Since '+elapsed(since,now)}</th></tr></thead>
      <tbody>{rows.map(r=><tr key={r.id}><td>{r.label}</td><td>{bytes(r.bytes-r.freed)}</td><td>{bytes(r.removable-r.freed)}</td>
        <td>{!!grew[r.id]&&(grew[r.id]!<0?'−':'+')+bytes(Math.abs(grew[r.id]!))}</td></tr>)}</tbody>
    </table>}
    {notes.map(note=><p key={note} className="caption">{note}</p>)}
    {!!row.models?.length&&<LocalModels host={host} models={row.models} now={now}/>}
  </div>
}

function LocalModels({host,models,now}:{host:string;models:Model[];now:number}){
  const others=models.filter(m=>!m.used_by.length)
  const about=(m:Model)=>[m.keeper,m.memory_bytes&&bytes(m.memory_bytes)+' of memory while it runs',
    m.used_at&&'last worked '+elapsed(m.used_at,now).toLowerCase(),!m.used_by.length&&'not used. To remove it: '+m.removal].filter(Boolean).join(', ')
  return <>
    <table aria-label={'Local models of '+hostName(host)}>
      <thead><tr><th>Local model</th><th>Size</th></tr></thead>
      <tbody>{models.map(m=><tr key={m.keeper+m.name}><td>{m.name}<small>{about(m)}</small></td><td>{bytes(m.bytes)}</td></tr>)}</tbody>
    </table>
    {others.length>0&&<p className="caption">What the pool does not use takes {bytes(others.reduce((n,m)=>n+m.bytes,0))}. Spool never removes a model.</p>}
  </>
}

export function Storage({app,poolHash}:{app:App;poolHash:string}){
  const [machines,set]=useState<Record<string,Machine>|null>(null)
  const [busy,start]=useState('')
  const [error,fail]=useState('')
  const trusted=!!app.session?.access.trusted
  // It reads every file that may go, so it can take minutes.
  async function run(host?:string){
    start(host??'all')
    fail('')
    try{
      const result=await app.call<{pool_sha256:string;machines:Record<string,Machine>}>(host?{op:'storage',host,free:true}:{op:'storage'})
      if(result.pool_sha256!==poolHash)throw Error()
      set(old=>host?{...old,...result.machines}:result.machines)
    }catch{
      fail(host?'Cleaning did not finish on '+hostName(host)+'. Measure again to see what is left.':'Storage could not be measured. Try again.')
    }
    start('')
  }
  return <section className="storagePanel" aria-busy={!!busy} aria-label="Storage">
    <div className="sectionHead">
      <h2>Storage</h2>
      {trusted?<button className="btn" disabled={!!busy} onClick={()=>void run()}>
        {busy==='all'?<LoaderCircle className="spin" size={16}/>:<ScanSearch size={16}/>}
        {busy==='all'?'Measuring…':machines?'Measure again':'Measure storage'}
      </button>:<button className="btn" onClick={app.requireTrust}>Review access</button>}
    </div>
    <p className="caption">What nobody needs any more and what can be made again. A shift frees it by itself when space gets short.</p>
    {error&&<p className="computeWarning" role="alert"><AlertCircle size={16}/>{error}</p>}
    {trusted&&machines&&<div className="storageMachines" aria-live="polite">
      {Object.entries(machines).sort(([a],[b])=>a==='local'?-1:b==='local'?1:a.localeCompare(b)).map(([host,row])=>
        <Kept key={host} host={host} row={row} now={app.now} busy={busy===host} disabled={!!busy} free={()=>void run(host)}/>)}
    </div>}
  </section>
}
