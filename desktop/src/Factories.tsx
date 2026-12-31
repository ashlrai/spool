import { useEffect, useState } from 'react'
import { Boxes, Check, ChevronRight, FolderOpen, Layers3, Pencil, X } from 'lucide-react'
import { count, displayName, elapsed, meterName, workerName } from './model'
import { Dot, IconButton, Mark, Modal, RadioItem, Spin } from './ui'
import { UpdateFor } from './Renewal'
import { Wordmark } from './Spools'
import type { App } from './useSpool'
import type { Barred, Changed, FactoryRow, Page } from './types'

const called=(id:string)=>meterName(id)===id?workerName(id):meterName(id)
const parts:Record<string,string>={windows:'plans',collectors:'how usage is read',
  groups:'accounts',resources:'settings of agents',actions:'routes',default:'the usual route',planner:'who may plan',
  check_inside:'where checks run',storage:'what Spool may clean up'}
const kinds:[keyof Changed,string,(id:string)=>string][]=[['added','New agents',called],['removed','No longer there',called],
  ['commands','Runs differently',called],['higher','Higher limits',called],['other','Also different',id=>parts[id]??id]]
/** What a person has to know before they allow the new version of a pool file. */
export function differences(changed:Changed){
  const most=8
  return kinds.flatMap(([kind,title,name])=>{
    const all=changed[kind]
    return all?[title+': '+all.slice(0,most).map(name).join(', ')+(all.length>most?' and '+(all.length-most)+' more':'')+'.']:[]
  }).join(' ')||'Spool does not know what is different, so look at the file first.'
}

/** Where the cause of a standstill can be seen. */
const cause:Record<string,[Page,string]>={queue:['queue','See the queue'],worker:['agents','See the agent'],keys:['agents','See the agents'],unread:['agents','See the agents']}
/** What stands still in this factory, the most expensive first, and nothing at all while all goes on. */
export function Standstill({app}:{app:App}){
  const rows=app.snapshot!.still??[]
  return rows.length>0&&<div className="notice warn still" role="status">{rows.map(({id,kind,key,what,says},i)=>{
    const [page,label]=cause[kind]??['improve','See the loop']
    return <div key={id}><p>{i?what:<b>{what}</b>}{says.slice(what.length)}</p>
      {/* No page tells more of a crash or of macOS. */}
      {kind==='ended'?<button className="link" disabled={app.pendingOp} onClick={()=>app.control('again')}>Start it now</button>:
        kind!=='crash'&&kind!=='closed'&&<button className="link" onClick={()=>app.navigate(page,kind==='worker'?key:undefined)}>{label}</button>}</div>})}</div>
}

/** What keeps Spool from a factory, and what a person can do about it. */
function reason({name,folder,denied}:Barred):[title:string,text:string]{
  const factory=displayName({name}),then=factory+' opens by itself'
  return [(denied?'Spool may not read ':'Spool cannot read ')+(folder??factory)+(denied?'':' yet'),
    folder?denied?'Turn '+folder+' on for Spool in System Settings, under Privacy & Security, Files & Folders. '+factory+' then opens by itself.':
      'macOS asks whether Spool may read this folder. Choose Allow, and '+then+'.':
      denied?'Its permissions keep Spool out. '+then+' once they do not.':'Its disk does not answer. '+then+' as soon as it does.']
}
function PrivacySettings({app}:{app:App}){
  const {folder,denied}=app.barred!
  return folder&&denied?<button className="btn" onClick={()=>app.perform(()=>app.call({op:'privacySettings'}))}>Open System Settings</button>:null
}
/** The whole window while the factory of last time cannot be read. */
export function BarredPage({app}:{app:App}){
  const [title,text]=reason(app.barred!)
  return <main className="welcome"><div className="welcomeInner">
    <div className="brand"><Mark size={34}/><strong><Wordmark height={32}/></strong></div>
    <div className="welcomeCopy" role="status"><h1>{title}</h1><p>{text}</p></div>
    <div className="welcomeActions"><PrivacySettings app={app}/>
      <button className="btn" onClick={()=>app.open({type:'switch'})}><Layers3 size={16}/>Switch factory</button></div>
  </div></main>
}

/** Lines above every page: what is wrong with this factory, and which other one works while it rests. */
export function Notices({app}:{app:App}){
  const {session,snapshot,readError,barred}=app
  // Home asks about it itself.
  const changed=app.page==='overview'?null:session?.changed,other=snapshot?.elsewhere
  if(!readError&&!changed&&!other&&!barred)return null
  return <div className="notices">
    {barred&&<div className="notice warn" role="status"><p><b>{reason(barred)[0]}.</b> {reason(barred)[1]}</p>
      <PrivacySettings app={app}/><IconButton icon={X} text="Dismiss" run={app.forgetBarred}/></div>}
    {readError&&<button className="noticeRow warn" onClick={app.choose}>{readError} Choose pool<ChevronRight size={16}/></button>}
    <UpdateFor app={app} why={readError}/>
    {changed&&<div className="notice warn" role="status">
      <p title={session?.file}><b>The pool file changed since you allowed it, so for now you can only look, pause and stop.</b> {differences(changed)}</p>
      <button className="btn" disabled={app.pendingOp} onClick={app.allow}>Allow this version</button></div>}
    {other&&<div className="notice" role="status"><p>{other.says}</p>
      <button className="link" disabled={app.pendingOp} onClick={()=>app.openFactory(other.id)}>Open it</button>
      <IconButton icon={X} text="Dismiss" run={()=>app.dismissFactory(other.id)}/></div>}
  </div>
}

/** The folder in short. The file is part of it only if it has a name of its own. */
function place(pool:string){
  const all=pool.replace(/[\\/]pool\.json$/,'').split(/[\\/]/)
  return (all.length>4?['…',...all.slice(-3)]:all).join('/')
}
function doing({state,running,waiting,finished_at}:FactoryRow,now:number){
  if(state==='unread')return 'Not read yet'
  if(running===null)return (state==='working'?'Working, but its':'Its')+' pool file cannot be read'
  const queue=waiting?', '+count(waiting,'job')+' waiting':''
  return state==='working'?'Working, '+count(running,'job')+' running'+queue:
    'Resting, '+(finished_at?'last job '+elapsed(finished_at,now).toLowerCase():'no job finished yet')+queue
}
function Row({app,row,rename}:{app:App;row:FactoryRow;rename:()=>void}){
  const name=displayName(row),Icon=row.open?Check:ChevronRight
  return <div className="radioItem factoryRow">
    <Layers3 size={20}/>
    <button title={row.pool} aria-current={row.open||undefined} disabled={app.pendingOp} onClick={()=>row.open?app.close():app.openFactory(row.id)}>
      <strong>{name}</strong><small><Dot tone={row.state==='working'?'good':/^(resting|unread)$/.test(row.state)?'dim':'warn'}/>{doing(row,app.now)}</small><small>{place(row.pool)}</small></button>
    <span><Icon size={16}/><IconButton icon={Pencil} text={'Rename '+name} run={rename}/></span>
  </div>
}
export function SwitchFactory({app}:{app:App}){
  const {call,report}=app
  const [list,setList]=useState<FactoryRow[]|null>(null)
  const [naming,setNaming]=useState('')
  useEffect(()=>{
    let done=false
    call<FactoryRow[]>({op:'factories'}).catch(e=>{report(e);return []}).then(list=>{if(!done)setList(list)})
    return()=>{done=true}
  },[call,report])
  const save=(row:FactoryRow,name:string)=>{
    if(name.trim()===row.name)setNaming('')
    else void app.nameFactory(row.id,name,list=>{setList(list);setNaming('')})
  }
  return <Modal app={app} title="Switch factory">
    <div className="body">
      {!list?<Spin text="Looking for factories…"/>:list.map(row=>row.id!==naming?
        <Row key={row.id} app={app} row={row} rename={()=>setNaming(row.id)}/>:
        <form key={row.id} className="radioItem factoryName" onSubmit={e=>{e.preventDefault();save(row,String(new FormData(e.currentTarget).get('name')))}}>
          <label className="field">Name<input name="name" autoFocus autoComplete="off" maxLength={60} defaultValue={row.name} placeholder="The name of its folder"/></label>
          <button className="btn primary" disabled={app.pendingOp}>Save</button>
          <button type="button" className="btn" onClick={()=>setNaming('')}>Cancel</button>
        </form>)}
      <RadioItem icon={FolderOpen} title="Open an existing pool" description="Choose its pool.json file." disabled={app.pendingOp} onClick={app.choose}/>
      <RadioItem icon={Boxes} title="Create a factory" description="Start with your accounts or a local model." onClick={()=>app.open({type:'factory'})}/>
    </div>
  </Modal>
}
