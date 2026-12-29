import { Copy } from 'lucide-react'
import table from '../../adapters/agents.json' with { type:'json' }
import workbenches from '../../adapters/workbenches.json' with { type:'json' }
import { Brand } from './brands'
import { referenceSurfaces } from './catalog-references'
import { IconButton } from './ui'
import type { App } from './useSpool'

type Row={id:string;name:string;mark:string;says:string;copy:string;what:string;reference?:boolean;persistent?:boolean;providerLink?:string}
type Agent={id:string;name:string;mark:string;kind?:string;program?:string;needs?:string;tried?:string;docs?:string}
const docs='https://spoolsf.com/docs/',agents=table as Agent[]
const coding=agents.filter(a=>a.program), names=new Set(coding.map(a=>a.name))
/** Existing connection paths, then clearly separate documentation references. */
const groups:[string,Row[]][]=[
  ['Coding agents',coding.map(({id,name,mark,kind,tried})=>({id,name,mark,...kind?
    {says:tried?'Has finished jobs for Spool':'Not tried yet. It starts the way its maker documents',copy:`spool pool --connect ${id} --project FOLDER`,what:'command'}:
    {says:'Spool reads what is left of its plan',copy:docs+'providers#choose-the-accounts',what:'link to the steps'}}))],
  // One that is a coding agent, too, is shown once, there.
  ['Persistent agents',agents.filter(a=>a.kind==='persistent'&&!names.has(a.name)).map(({id,name,mark,needs,docs:providerLink})=>
    ({id,name,mark,says:needs!.replaceAll('`',''),copy:docs+'persistent-agents#what-each-one-needs',what:'link to the steps',persistent:true,providerLink}))],
  ['Apps for many agents',workbenches.map(({id,name,mark,folder})=>
    ({id,name,mark,says:'An agent can go on from a workspace in '+folder,copy:docs+'providers#go-on-from-another-app',what:'link to the steps'}))],
  ...(['desktop','server'] as const).map((group):[string,Row[]]=>[
    group==='desktop'?'Other desktop and cloud surfaces (reference only)':'Potential model servers (reference only)',
    referenceSurfaces.filter(r=>r.group===group).map(({id,name,mark,says,url})=>({id,name,mark,says,copy:url,what:'official documentation',reference:true})),
  ]),
]

export function Joins({app,query}:{app:App;query:string}){
  const {workers={},accounts=[]}=app.snapshot??{}
  const configured=new Set(accounts.map(a=>a.teammate?.kind))
  const here=new Set([...Object.entries(workers).flatMap(([id,w])=>[id,w.provider]),...configured])
  return <>{groups.map(([title,all])=>{
    const rows=all.filter(r=>r.name.toLowerCase().includes(query.trim().toLowerCase()))
    return rows.length>0&&<section key={title} aria-label={title}>
      <div className="sectionHead"><h2>{title}</h2></div>
      {rows.some(r=>r.persistent)&&<p className="caption">A configured teammate is not a confirmed provider session. Use its own app to check access.</p>}
      {rows.map(r=><div key={r.id} className="cnEntry cnJoin">
        <Brand id={r.mark} size={20}/>
        <span className="cnTitle"><strong>{r.name}</strong></span>
        <span className="secondary">{r.says}{r.providerLink&&<> <button type="button" className="link" aria-label={`Copy provider link for ${r.name}`} onClick={()=>void app.copy(r.providerLink!)}>Copy provider link</button></>}</span>
        <span className="secondary">{r.reference?'Reference only':r.persistent?configured.has(r.id)&&'Configured':here.has(r.id)&&'Connected'}</span>
        <IconButton icon={Copy} text={`Copy the ${r.what} for ${r.name}`} run={()=>void app.copy(r.copy)}/>
      </div>)}
    </section>})}</>
}
