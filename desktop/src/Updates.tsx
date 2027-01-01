import { useCallback, useEffect, useRef, useState } from 'react'
import { AlertCircle, ArrowRight, CalendarClock, ChevronDown, History, LoaderCircle, MonitorCog, Play, RefreshCw, ShieldCheck, SlidersHorizontal } from 'lucide-react'
import { absolute, count, duration, elapsed, pretty, staleQueue, until } from './model'
import { hostName } from './names'
import { useLasting } from './lasting'
import { Itself, type Renewal } from './Renewal'
import { bytes } from './Storage'
import type { Maintenance } from './types'
import { CheckRow, Dot, Empty, Host, ResourceName, Spin } from './ui'
import { Reader, WhatsNew } from './WhatsNew'
import type { App } from './useSpool'

type Tool = {
  current:string|null; available:string|null; manager:string; state:string; detail:string; observed_at:number
  since?:number
}
type Machine = {observed_at:number; platform:string; tools:Record<string,Tool>; scan_failed?:false}
type Inventory = Machine|{scan_failed:true; previous?:Machine|null}|null
type Policy = {
  pool_sha256:string; hosts:string[]; tools:string[]; integrations:boolean; cleanup?:boolean
  news?:boolean; news_readers?:string[]; improve?:{with:{mission:string}}
  spool_cli:boolean; spool_desktop:boolean; source:boolean; interval_hours:number
}
type StorageReceipt = {
  freed_bytes?:number; busy?:boolean; scan_failed?:boolean
  complete?:boolean; observed_at?:number; refused_count?:number
}
type Last = {
  at:number; retry:boolean
  storage?:Record<string,StorageReceipt>|null
  updates:Record<string,{status:string; actions?:{tool:string; status:string}[]}>
}
type Check = {as_of:number; pool_sha256:string; machines:Record<string,Inventory>}
type Report = {
  as_of:number; pool_sha256:string; policy:Policy|null; policy_sha256:string|null; authorized:boolean
  tools:string[]; machines:Record<string,Inventory>; source_supported:boolean
  maintaining:boolean; next_at:number|null; last:Last|null; checked?:Check; spool:Renewal
}
type Props = {app:App}
type Data = {report:Report; now:number; unavailable:boolean}
const digest=(s:unknown)=>typeof s==='string'&&/^[a-f0-9]{64}$/.test(s)
const names:Record<string,string>={
  agy:'Antigravity',claude:'Claude Code',codex:'Codex CLI',grok:'Grok Build TUI',devin:'Devin CLI',
  gemini:'Gemini CLI',ollama:'Ollama',lms:'LM Studio CLI','cursor-cli':'Grok Build CLI (former Cursor CLI)',
  'claude-desktop':'Claude Desktop','claude-duet':'Claude Duet',chatgpt:'ChatGPT','codex-app':'Codex',
  'devin-desktop':'Devin Desktop','grok-bot':'Grokbot',chrome:'Google Chrome','lm-studio':'LM Studio',cursor:'Grok Build Desktop (former Cursor)',
}
const managers:Record<string,string>={
  'homebrew-formula':'Homebrew','homebrew-cask':'Homebrew Cask',npm:'npm',app:'Desktop app',
  native:'Native',system:'System',unknown:'Unknown manager',none:'',
}
export const states:Record<string,string>={
  available:'Update ready',current:'Up to date',missing:'Not installed',running:'In use',
  manual:'Manual update',unknown:'Unknown',installed:'Installed',no_release:'No release',ready:'Registered',
}
function tone(state:string){
  if(['current','updated','observed','complete'].includes(state))return 'good'
  if(['available','staged','ready'].includes(state))return 'blue'
  if(['failed','error'].includes(state))return 'bad'
  if(['blocked','held','unavailable','unknown','running','manual','pending','deferred'].includes(state))return 'warn'
  return 'dim'
}
function ToolName({id}:{id:string}){
  return <ResourceName id={id==='lms'?'lmstudio':id==='claude'?'claude-code':id==='gemini'?'gemini-cli':id}>{names[id]??pretty(id)}</ResourceName>
}
function State({state,text}:{state:string;text?:string}){
  return <span className={'status '+tone(state)}><Dot tone={tone(state)}/>{text??states[state]??pretty(state)}</span>
}
function hostsOf(report:Report){return ['local',...Object.keys(report.machines).filter(h=>h!=='local').sort()]}
function prior(item:Inventory){return item?.scan_failed?item.previous:item}
function scopeSummary(p:Policy){
  return [p.tools.length?count(p.tools.length,'tool'):'',
    p.news?p.improve?'Changelogs and improvements':p.news_readers?.length?'Changelog reading':'Changelogs':'',p.integrations?'Integrations':'',p.cleanup?'Cleanup':'',p.spool_cli?'Your own builds':''].filter(Boolean).join(', ')
}
function interval(hours:number){return hours===1?'Every hour':'Every '+hours+' hours'}

// A CLI policy may target a subset of the fleet. Only preselect the desktop's
// whole-fleet switch when the host set matches exactly.
function draftFor(report:Report,allIn:boolean):Maintenance{
  const p=report.policy, hosts=hostsOf(report)
  const fleet=allIn&&hosts.length>1&&hosts.length===p?.hosts.length&&hosts.every(h=>p.hosts.includes(h))
  const spoolDesktop=report.source_supported&&!!p?.spool_desktop
  return {fleet,tools:p?.tools??[],intervalHours:p?.interval_hours??6,
    integrations:!!p?.integrations,cleanup:!!p?.cleanup,news:!!p?.news,newsReaders:p?.news_readers??[],keepImprove:!!p?.improve,spoolCli:!!p?.spool_cli,spoolDesktop,source:spoolDesktop&&!!p?.source}
}

function Editor({app,report,allIn,busy,cancel,save}:{app:App;report:Report;allIn:boolean;busy:boolean;cancel:()=>void;save:(p:Maintenance)=>void}){
  const [draft,set]=useLasting('upkeep.draft',draftFor(report,allIn))
  const patch=(v:Partial<Maintenance>)=>set(prev=>({...prev,...v}))
  const hosts=hostsOf(report)
  const targets=draft.fleet?hosts:['local']
  const detected=report.tools.filter(id=>targets.some(h=>prior(report.machines[h])?.tools[id]?.current))
  const enabled=draft.tools.length>0||draft.integrations||draft.spoolCli||draft.cleanup||draft.news
  const differentHosts=report.policy&&(targets.length!==report.policy.hosts.length||targets.some(h=>!report.policy!.hosts.includes(h)))
  return <div className="upEditor">
    <div className="upSchedule">
      <label>Check when idle<select value={draft.intervalHours} onChange={e=>patch({intervalHours:Number(e.target.value)})}>
        {Array.from({length:24},(_,i)=><option key={i} value={i+1}>{interval(i+1)}</option>)}
      </select></label>
      <CheckRow title="Include connected machines" disabled={!allIn||hosts.length<2} checked={draft.fleet}
        detail={!allIn?'Requires all-in access.':hosts.length<2?'No remote machines configured.':hosts.slice(1).join(', ')} onChange={fleet=>patch({fleet})}/>
    </div>
    <div className="upChoices">
      <div className="upGroup">
        <h3>On approved machines</h3>
        <CheckRow title="Changelogs" detail="Follow the official changelogs of the tools your workers use." checked={!!draft.news}
          onChange={news=>patch({news,newsReaders:news?draft.newsReaders:[]})}/>
        {draft.news&&<Reader app={app} value={draft.newsReaders??[]} set={newsReaders=>patch({newsReaders})}/>}
        {!!draft.newsReaders?.length&&report.policy?.improve&&<CheckRow title="Queue improvements" detail={'Turn what Spool should adopt into tested jobs, one at a time, using '+report.policy.improve.with.mission.split(/[\\/]/).pop()+'.'}
          checked={!!draft.keepImprove} onChange={keepImprove=>patch({keepImprove})}/>}
        <CheckRow title="Integrations" detail="Refresh connectors, plugins, MCP servers and SDKs."
          checked={draft.integrations} onChange={integrations=>patch({integrations})}/>
        <CheckRow title="Storage cleanup" detail="Remove work folders of finished programs and caches of deleted repositories, and unused builds and caches when space is short."
          checked={!!draft.cleanup} onChange={cleanup=>patch({cleanup})}/>
      </div>
      {(report.spool.registered||draft.spoolCli)&&<div className="upGroup">
        <h3>Spool on this computer</h3>
        <CheckRow title="Replace your own builds too" detail={'The builds of Spool that you registered here give way to newer releases.'+(report.source_supported?' The app is built from their source.':'')}
          checked={draft.spoolCli} onChange={on=>patch({spoolCli:on,spoolDesktop:on&&report.source_supported,source:on&&report.source_supported})}/>
      </div>}
    </div>
    <div className="upGroup">
      <div className="upLine">
        <h3>Provider tools <small>{draft.tools.length} selected</small></h3>
        <div className="upActions">
          <button className="link" disabled={!detected.length} onClick={()=>patch({tools:detected})}>Select installed ({detected.length})</button>
          <button className="link" disabled={!draft.tools.length} onClick={()=>patch({tools:[]})}>Clear</button>
        </div>
      </div>
      <p className="caption">Spool can update selected tools wherever they’re installed on the approved machines. Missing tools stay uninstalled.{prior(report.machines.local)?.platform==='macos'&&' An app on this Mac that has its update ready restarts once nobody is here and nothing works in it.'}</p>
      <div className="upToolPicker">{report.tools.map(id=><label key={id}>
        <input type="checkbox" checked={draft.tools.includes(id)} onChange={e=>patch({tools:e.target.checked?[...draft.tools,id]:draft.tools.filter(t=>t!==id)})}/>
        <ToolName id={id}/>
      </label>)}</div>
    </div>
    <div className="upFooter">
      <div>
        <b>{targets.map(hostName).join(', ')}</b>
        {differentHosts&&<p className="warn">This replaces the machine list in the saved policy.</p>}
        <p>{enabled?'Approval enables recurring maintenance while Spool is open.':'Choose at least one task or tool to continue.'}</p>
      </div>
      <div className="upActions">
        <button className="btn" disabled={busy} onClick={cancel}>Cancel</button>
        <button className="btn primary" disabled={busy||!enabled} onClick={()=>save(draft)}><ShieldCheck size={15}/>Approve maintenance</button>
      </div>
    </div>
  </div>
}

function storageResult(host:string,row:StorageReceipt){
  const {freed_bytes:freed,busy,scan_failed,complete,observed_at,refused_count}=row
  const result=(status:string,text:string)=>({host,status,text,observed_at})
  if(scan_failed)return result('unavailable','Cleaning unavailable')
  if(busy)return result('held','Another cleaning was at work')
  const saved=typeof freed==='number'&&freed>=0?(freed?bytes(freed)+' freed':'Nothing freed'):'Freed bytes unknown'
  const refused=typeof refused_count==='number'&&refused_count>0?'; '+count(refused_count,'root')+' not searched':''
  if(complete===false)return result('held','Incomplete scan; '+saved+refused)
  if(refused)return result('held',saved+refused)
  if(complete!==true||refused_count!==0||typeof freed!=='number'||freed<0)
    return result('unknown','Scan coverage unknown; '+saved)
  return result(freed?'updated':'current',saved)
}

function Receipt({last}:{last:Last}){
  const actions=Object.entries(last.updates).flatMap(([host,row])=>row.status==='unavailable'
    ?[{host,tool:'',status:row.status}]:(row.actions??[]).map(a=>({host,tool:a.tool,status:a.status})))
  const storage=Object.entries(last.storage??{}).map(([host,row])=>storageResult(host,row))
  const total=actions.length+storage.length
  if(!total)return null
  const issues=[...actions,...storage].filter(row=>!['observed','updated','current'].includes(row.status)).length
  return <details className="upReceipts">
    <summary><History size={14}/>Last run, {count(total,'result')}{issues>0&&<span className="warn">{issues} to review</span>}<ChevronDown size={14}/></summary>
    {storage.map(({host,status,text,observed_at})=><div className="upLine" key={host+'/storage'}>
      <span className="inlineName" title={typeof observed_at==='number'?absolute(observed_at):undefined}><Host name={host==='local'?null:host}/>Storage</span>
      <State state={status} text={text}/>
    </div>)}
    {actions.map(({host,tool,status})=><div className="upLine" key={host+'/'+tool}>
      <span className="inlineName"><Host name={host==='local'?null:host}/>{tool&&<ToolName id={tool}/>}</span>
      <State state={status}/>
    </div>)}
  </details>
}

// A staged update checks every registered factory. This queue alone cannot say when it can restart.
function UpdateWait({app}:Props){
  const s=app.snapshot!,{running=0}=s.queue.counts
  const known=app.reportedFactsBound&&!staleQueue(s,app.readError)&&s.queue.unreadable===0&&
    Number.isSafeInteger(running)&&running>=0
  return <div className="upLine" role="group" aria-label="Update wait">
    <div>
      <p>{known?'This queue reports '+(running?count(running,'running job'):'no running jobs')+'.':'Current queue activity is unknown.'}</p>
      <p className="caption">Spool checks every registered factory on this computer.</p>
    </div>
    {known&&<button className="link" onClick={()=>app.navigate('queue')}>View queue</button>}
  </div>
}

// The queue's receipt is independent of this app's local maintenance request.
function HoldReceipt({app,report,now}:{app:App;report:Report;now:number}){
  const s=app.snapshot
  const matches=!!s&&s.pool_sha256===report.pool_sha256&&Number.isSafeInteger(now)&&Number.isSafeInteger(s.as_of)&&s.as_of>0&&s.as_of<=now
  const h=matches?s!.queue.hold:undefined
  const fresh=matches&&!staleQueue(s!,app.readError)
  const valid=!!h&&h.reason==='update'&&Number.isSafeInteger(h.until)&&h.until>0
  const text=!matches||h&&!valid?'Queue update hold status unavailable.':
    valid&&h!.until<=now?'Last reported update hold deadline has passed. Current hold status is unknown.':
    valid&&fresh?'Queue reports an update hold. New work waits.':
    valid?'Last queue reading reported an update hold. Current hold status is unknown.':
    fresh?'No update hold in the last queue reading.':'Last queue reading reported no update hold. Current hold status is unknown.'
  return <div role="group" aria-label="Queue update hold">
    <p className="caption">{text}{valid&&<> Reported deadline: {absolute(h!.until)}.</>}</p>
    {matches&&<p className="caption">Queue read {elapsed(s!.as_of,now)}. This does not establish which maintenance step is running.</p>}
  </div>
}

type Administration=Data&{
  app:App;
  allIn:boolean; busy:boolean; running:boolean; onSave:(p:Maintenance|null)=>void; onRun:()=>void
}
function Schedule({app,report,now,unavailable,allIn,busy,running,onSave,onRun}:Administration){
  const [view,set]=useLasting<'edit'|'revoke'|null>('upkeep.view',null)
  const {policy:p,authorized,last,next_at:next}=report
  const active=authorized&&p
  // The session can explain a mismatch. Only the bridge says what is approved now.
  const pin=app.session?.maintenance
  const open=()=>set('edit'), close=()=>set(null)
  return <section className="upScheduleBox" aria-label="Automatic maintenance">
    <div className="upLine">
      <h2 className="inlineName"><CalendarClock size={18}/>Automatic maintenance</h2>
      {unavailable?<State state="unknown" text="Status unavailable"/>:
        running?<State state="available" text="Running"/>:active?<State state="current" text="Approved on this device"/>:
        p?<State state="held" text="Review required"/>:<State state="missing" text="Off"/>}
    </div>
    {p?<div className="upFacts">
      <div><small>{unavailable?'Last reported scope':'Scope'}</small><b>{scopeSummary(p)}</b><small>{p.hosts.map(hostName).join(', ')}</small></div>
      <div><small>Frequency</small><b>{interval(p.interval_hours)}</b></div>
      <div><small>Last completed run</small><b title={last?absolute(last.at):undefined}>{last?elapsed(last.at,now):'None recorded'}</b></div>
      <div><small>{last?.retry?'Next retry':'Next run'}</small>
        <b title={!unavailable&&active&&next?absolute(next):undefined}>{unavailable?'Unknown':!active?'Off':running?'In progress':next==null?'—':next<=now?'When idle':'In '+until(next,now)}</b>
      </div>
    </div>:!unavailable&&<p>Choose the tools and machines Spool can maintain when the factory is idle.</p>}
    <HoldReceipt app={app} report={report} now={now}/>
    {!unavailable&&p&&!active&&<p className="upAttention">{digest(pin)&&pin!==report.policy_sha256?
      'The saved policy differs from the one approved on this device.':
      'This device has no matching approval. The scope may be unchanged.'} You can review the scope without approving it.</p>}
    {!unavailable&&active&&<p className="caption">Runs while Spool is open and the factory is idle.</p>}
    {last?.retry&&<p className="upAttention">Part of the last run was unavailable.{!unavailable&&active&&' Spool schedules another attempt after 15 minutes.'}</p>}
    {last&&<Receipt last={last}/>}
    {view==='edit'?<Editor app={app} report={report} allIn={allIn} busy={busy} cancel={close} save={onSave}/>:
     view==='revoke'?<div className="upFooter">
       <p>Remove this factory’s saved policy and stop future automatic maintenance?</p>
       <div className="upActions"><button className="btn" disabled={busy} onClick={close}>Cancel</button>
         <button className="btn upDanger" disabled={busy} onClick={()=>onSave(null)}>Confirm removal</button>
       </div>
     </div>:
     !unavailable&&<div className="upLine upControls">
       <div className="upActions">
         <button className={active?'btn':'btn primary'} disabled={busy} onClick={open}>
           <SlidersHorizontal size={15}/>{active?'Edit scope':p?'Review scope':'Set up maintenance'}
         </button>
         {p&&<button className="link upRevoke" disabled={busy} onClick={()=>set('revoke')}>{active?'Revoke approval':'Remove policy'}</button>}
       </div>
       {active&&<button className="btn primary" disabled={busy} onClick={onRun}>
         {running?<LoaderCircle className="spin" size={14}/>:<Play size={14}/>}{running?'Running…':'Run maintenance'}
       </button>}
     </div>}
  </section>
}

const filterLabels=['Installed','Available','Review','All'] as const
type Filter=typeof filterLabels[number]
function shows(tool:Tool|undefined,filter:Filter){
  if(filter==='All')return true
  if(!tool)return false
  if(filter==='Installed')return !!tool.current||tool.state==='manual'
  if(filter==='Available')return tool.state==='available'
  return ['manual','running','blocked','failed','unknown'].includes(tool.state)
}
const advice:Record<string,string>={
  use_app_updater:'Update in the app',use_vendor_updater:'Use the vendor updater',version_not_reported:'Version not reported',
  update_lms_with_lm_studio:'Update LM Studio or run lms daemon update.',
  process_running:'Quit and check again',process_state_unavailable:'Could not check activity',plan_changed:'Check versions again',
  managed_installation:'Managed installation',recovery_required:'Review the previous update',unsupported_package:'Package unsupported',
  app_stays_open:'It did not end when asked',restart_brought_nothing:'Its own updater did nothing',
  npm_too_old:'It needs npm 11 or newer',npm_not_found:'Spool finds no npm for it',not_writable:'Spool may not write there',
  does_not_start:'It does not start. Install it again',new_version_does_not_start:'The new version did not start, so the old one stays',
  signature_mismatch:'Somebody else signed it, so it stays closed',unsupported_platform:'Platform unsupported',release_unavailable:'Release check unavailable',inventory:'Check for updates',
}
// Why it was no good moment for a restart, or what came of it.
const moments:Record<string,string>={
  person_at_work:'until nobody is at this computer',app_in_front:'until it is not in front',busy_inside:'something works in it',
  asked_from_inside:'something works in it',used_elsewhere:'an agent uses it',
}
const isApp=(tool:Tool)=>['app','homebrew-cask'].includes(tool.manager)
/** It has its update ready. */
const restarts=(tool:Tool)=>isApp(tool)&&tool.state==='available'&&tool.detail!=='newer_release'
/** What a person wants to know beside the state. */
function hint(tool:Tool,now:number){
  const waits=tool.since?now-tool.since:0,app=isApp(tool)
  if(restarts(tool))return 'For '+duration(waits)+(moments[tool.detail]?', '+moments[tool.detail]:'')
  const behind=app&&!!tool.current&&!!tool.available&&tool.current!==tool.available&&!restarts(tool)
  if((behind||tool.state==='running')&&app&&waits>=86400)return 'Not downloaded for '+duration(waits)
  return advice[tool.detail]??(shows(tool,'Review')?pretty(tool.detail):null)
}
function ToolInventory({report,now,unavailable,spool}:Data&{spool:Renewal}){
  // Reported cloud/worker receipts are visible here too. They must never
  // expand the machine set eligible for a maintenance policy.
  const hosts=[...new Set([...hostsOf(report),...spool.computers.map(c=>c.id)])]
  const [selected,select]=useLasting('upkeep.host','*')
  const host=hosts.includes(selected)?selected:'*'
  const shown=host==='*'?hosts:[host]
  const [filter,setFilter]=useLasting<Filter>('upkeep.filter','Installed')
  const machine=(h:string)=>prior(report.machines[h])
  const failed=(h:string)=>report.machines[h]?.scan_failed||report.checked?.machines[h]?.scan_failed&&
    (machine(h)?.observed_at??0)<=report.checked.as_of
  const rows=shown.flatMap(h=>machine(h)?report.tools.filter(id=>shows(machine(h)?.tools[id],filter)).map(id=>({h,id,tool:machine(h)?.tools[id]})):[])
  const offers=(h:string)=>Object.values(machine(h)?.tools??{}).filter(t=>shows(t,'Available')).length
  const ordering=(tool?:Tool)=>tool?.state==='available'?0:shows(tool,'Review')?1:tool?.current?2:3
  rows.sort((a,b)=>ordering(a.tool)-ordering(b.tool)||hosts.indexOf(a.h)-hosts.indexOf(b.h)||(names[a.id]??a.id).localeCompare(names[b.id]??b.id))
  const systems=spool.computers.filter(c=>shown.includes(c.id))
  const observations=shown.flatMap(h=>{
    const at=machine(h)?.observed_at
    return at?[at]:[]
  })
  const seen=observations.length?Math.min(...observations):null
  return <section className="upInventory">
    <div className="sectionHead">
      <h2>Software updates</h2>
      {seen&&<span className="secondary" title={absolute(seen)}>Oldest inventory scan, {elapsed(seen,now)}</span>}
    </div>
    <div className="upMachines" role="group" aria-label="Machines">
      <button aria-pressed={host==='*'} onClick={()=>select('*')}>All machines</button>
      {hosts.map(h=><button key={h} aria-pressed={h===host} onClick={()=>select(h)}>
        <Host name={h==='local'?null:h}/>
        {failed(h)?<AlertCircle className="warn" size={15} aria-label="Check failed"/>:
          offers(h)>0&&<span className="upOffer" aria-label={count(offers(h),'update')}>{offers(h)}</span>}
      </button>)}
    </div>
    {shown.filter(failed).map(h=><p className="upAttention" key={h}>{hostName(h)} could not be checked.{machine(h)?' Showing earlier observations.':''}</p>)}
    {shown.filter(h=>!machine(h)&&!failed(h)).map(h=><p className="caption" key={h}>{hostName(h)}: provider software not checked.</p>)}
    {observations.length>0&&<div className="upLine upFilters">
      <div className="segmented" role="group" aria-label="Filter provider software">
        {filterLabels.map(label=><button key={label} aria-pressed={label===filter} onClick={()=>setFilter(label)}>{label}
          <span>{shown.reduce((n,h)=>n+(machine(h)?report.tools.filter(id=>shows(machine(h)?.tools[id],label)).length:0),0)}</span>
        </button>)}
      </div>
      {host!=='*'&&machine(host)&&<span className="secondary">{machine(host)?.platform==='macos'?'macOS':pretty(machine(host)!.platform)}</span>}
    </div>}
    {!systems.length&&!rows.length?<Empty icon={MonitorCog} title="No software inventory yet" body="Choose Check for updates to read installed versions and look for releases."/>:
      <div className="tableWrap upTable"><table aria-label={'Software on '+(host==='*'?'all machines':hostName(host))}>
        <thead><tr><th>Software</th><th>Installed</th><th>Available</th><th>Status</th><th>Scope</th></tr></thead>
        <tbody>{systems.map(c=>{
          // The self-update receipt can cover multiple installations on a
          // computer. Its state "current" also covers unmanaged builds and
          // missing workers, and hosted rows may be self-reported. Don't turn
          // those into an inferred version match or an approval.
          const current=c.id==='local'&&spool.on===true&&!spool.registered&&
            c.state==='current'&&spool.answer.startsWith('Everything is current.')
          const words=unavailable?'Last report':c.waits?'Waiting':current?'Up to date':c.state==='current'?'Reported':'Status not reported'
          const waits=c.waits&&!spool.answer.includes(c.waits)?c.waits:null
          return <tr key={c.id+'/spool'}>
            <td><div className="upSoftware"><ResourceName id="spool">Spool</ResourceName><small title={hostName(c.id)}>{hostName(c.id)}</small></div></td>
            <td className="upInstalled upSpoolVersions" colSpan={2}>{c.has}</td>
            <td className="upStatus"><State state={unavailable?'unknown':c.waits?'held':current?'current':'unknown'} text={words}/>{waits&&<small>{waits}</small>}</td>
            <td className="upScope"><span className="secondary">{c.id==='local'&&!unavailable&&spool.on!=null?spool.on?'Self-update on':'Self-update off':'Not reported'}</span>
              {!!c.at&&<small title={absolute(c.at)}>{elapsed(c.at,now)}</small>}</td>
          </tr>
        })}{rows.map(({h,id,tool})=>{
          const selected=!!report.policy?.hosts.includes(h)&&report.policy.tools.includes(id)
          const state=tool?.state
          const extra=tool&&hint(tool,now)
          const checked=tool?.observed_at
          const earlier=unavailable||failed(h)
          const status=tool&&(restarts(tool)?'Waits for a restart':states[tool.state]??pretty(tool.state))
          const detail=[hostName(h),tool&&(managers[tool.manager]??tool.manager)].filter(Boolean).join(', ')
          return <tr key={h+'/'+id}>
            <td><div className="upSoftware"><ToolName id={id}/><small title={detail}>{detail}</small></div></td>
            <td className="upInstalled">{tool?.current??'—'}</td>
            <td className="upTarget"><ArrowRight size={13} aria-hidden/><span className={!earlier&&state==='available'?'blue':''}>{tool?.available??'—'}</span></td>
            <td className="upStatus">{tool?<State state={earlier?'unknown':tool.state} text={earlier?'Last: '+status:status}/>:<span className="secondary">Not checked</span>}
              {extra&&<small>{extra}</small>}</td>
            <td className="upScope"><span className={!unavailable&&selected&&report.authorized?'good':'secondary'}>
              {unavailable?'Unknown':selected?report.authorized?'Approved':'Selected':'Excluded'}</span>
              {!!checked&&<small title={absolute(checked)}>{elapsed(checked,now)}</small>}
            </td>
          </tr>
        })}</tbody>
      </table></div>}
    {observations.length>0&&!rows.length&&<p className="caption upNone">No provider tools match this filter.</p>}
  </section>
}

type Action='status'|'check'|'run'
function validStatus({as_of:at,pool_sha256:pool,policy,policy_sha256:hash,authorized,maintaining}:Report){
  return Number.isSafeInteger(at)&&at>0&&at<=Math.floor(Date.now()/1000)&&digest(pool)&&
    typeof authorized==='boolean'&&typeof maintaining==='boolean'&&
    (policy===null?hash===null&&!authorized:policy?.pool_sha256===pool&&digest(hash))
}
const messages:Record<string,string>={
  complete:'Maintenance pass finished. Review the results below.',
  disabled:'Maintenance has been disabled.',deferred:'Deferred until the queue has stopped and every agent call has ended.',
  not_due:'Maintenance is not due yet.',
}
function Board({app}:Props){
  const {call,session,spool:local}=app
  const announced=useRef(local)
  useEffect(()=>{announced.current=local},[local])
  const [report,set]=useState<(Report&{atStart:Renewal|null})|null>(null)
  const [busy,start]=useState<Action|null>(null)
  const [error,fail]=useState('')
  const [message,say]=useState('')
  const sequence=useRef(0), pending=useRef(false)
  const load=useCallback(async(action:Action)=>{
    if(pending.current)return
    pending.current=true
    const request=++sequence.current
    start(action)
    if(action!=='status')say('')
    try{
      if(action==='run'){
        const result=await call<{status:string}>({op:'maintain',ifDue:false})
        if(request!==sequence.current)return
        say(messages[result.status]??'Maintenance needs review.')
      }
      const atStart=announced.current
      const next=await call<Report>({op:'upkeep',refresh:action==='check'})
      if(request!==sequence.current)return
      if(next.checked&&next.checked.pool_sha256!==next.pool_sha256)throw Error('The factory changed during this check. Check again.')
      if(!validStatus(next)){fail('Could not verify maintenance status on this device.');return}
      set(old=>({...next,atStart,checked:next.checked??(old?.pool_sha256===next.pool_sha256?old.checked:undefined)}))
      if(action==='check'){
        const failed=Object.values(next.checked?.machines??{}).filter(m=>m?.scan_failed).length
        say(failed?count(failed,'machine')+' could not be checked. Review the inventory below.':'Update check finished.')
      }
      fail('')
    }catch(e){
      if(request===sequence.current)fail(action==='status'?'Could not read maintenance settings on this device.':e instanceof Error?e.message:String(e))
    }finally{
      if(request===sequence.current){pending.current=false;start(null)}
    }
  },[call])
  useEffect(()=>{
    set(null)
    void load('status')
    // Local reads only. Network checks and manual runs have separate controls.
    const poll=setInterval(()=>{if(!document.hidden)void load('status')},20000)
    return ()=>{clearInterval(poll);sequence.current++;pending.current=false}
  },[load,session])
  const {on,ready,works}=local??{}
  useEffect(()=>void load('status'),[load,on,ready,works])
  const mismatch=!!report&&!!app.snapshot&&app.snapshot.pool_sha256!==report.pool_sha256
  // A read begun before a newer local announcement cannot restore old local
  // readiness, even if it arrives later. Its remote rows belong to its pool.
  const spool=mismatch?(local&&{...local,computers:local.computers.filter(c=>c.id==='local')}):local&&report&&report.atStart!==local
    ?{...local,computers:[...local.computers.filter(c=>c.id==='local'),...report.spool.computers.filter(c=>c.id!=='local')]}
    :report?.spool??local
  const running=busy==='run'||!!report?.maintaining
  // Local status polls every 20 seconds. As with the queue, age the reading on screen. A check or a
  // pass of this page takes longer than that, and nothing is read meanwhile.
  const problem=mismatch?'The factory changed. Reload its status before continuing.':error||
    ((!busy||busy==='status')&&report&&Math.floor(Date.now()/1000)-report.as_of>=30?'The last maintenance reading is out of date.':'')
  const locked=!!busy||running||app.pendingOp
  return <div className="view updatesView">
    {spool?<Itself app={app} spool={spool} showComputers={!report||mismatch}><button className="btn" disabled={locked||mismatch} onClick={()=>void load('check')}>
      <RefreshCw className={busy==='check'?'spin':''} size={15}/>{busy==='check'?'Checking…':spool.failed?'Try again':'Check for updates'}
    </button></Itself>:<h1>Updates</h1>}
    {problem?<div className="upLine upError" role="alert"><span>{problem}</span>
      <button className="btn" title="Read local maintenance settings again" disabled={!!busy||app.pendingOp} onClick={()=>void load('status')}>Retry</button></div>:
     message&&<div className="upMessage" role="status">{message}</div>}
    {!report||mismatch?!problem&&<Spin text="Reading maintenance settings…"/>:
      <>
        {!problem&&spool?.on===true&&spool.ready&&spool.works===true&&<UpdateWait app={app}/>}
        <WhatsNew app={app} locked={locked||mismatch}/>
        <Schedule app={app} key={report.policy_sha256??'none'} report={report} now={app.now} allIn={!!session?.access.allIn} unavailable={!!problem} busy={locked||!!problem}
          running={running} onSave={p=>void app.configureMaintenance(p)} onRun={()=>void load('run')}/>
        <ToolInventory report={report} now={app.now} unavailable={!!problem} spool={spool??report.spool}/>
      </>}
  </div>
}

export function Updates({app}:Props){
  const ws=app.session!
  return <Board key={[ws.token,ws.maintenance,ws.access.allIn].join('/')} app={app}/>
}
