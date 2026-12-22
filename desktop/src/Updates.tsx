import { useCallback, useEffect, useRef, useState } from 'react'
import { AlertCircle, ArrowRight, CalendarClock, ChevronDown, History, LoaderCircle, MonitorCog, Play, RefreshCw, ShieldCheck, SlidersHorizontal } from 'lucide-react'
import { absolute, elapsed, pretty, until } from './model'
import { bytes, type StorageObservation } from './Storage'
import type { Maintenance } from './types'
import { CheckRow, Dot, Empty, Host, Mark, ResourceName, Spin } from './ui'
import { Reader, WhatsNew } from './WhatsNew'
import type { App } from './useSpool'
import './Updates.css'

type Tool = {
  current:string|null; available:string|null; manager:string; state:string; detail:string; observed_at:number
}
type Machine = {observed_at:number; platform:string; tools:Record<string,Tool>; scan_failed?:false}
type Inventory = Machine|{scan_failed:true; previous?:Machine|null}|null
type Policy = {
  hosts:string[]; tools:string[]; models:boolean; qualify:boolean; integrations:boolean; cleanup?:boolean
  news?:boolean; news_readers?:string[]; improve?:{with:{mission:string}}
  spool_cli:boolean; spool_desktop:boolean; source:boolean; interval_hours:number
}
type Release = {
  status:string; reason?:string|null; latest?:string|null; installed?:string|null; staged?:string|null
  previous?:string|null; pending?:boolean; managed?:boolean; installed_source?:boolean; source?:boolean
  installed_sha?:string|null; staged_sha?:string|null
}
type Releases = {cli:Release|null; desktop:Release|null; deferred?:string}
type Last = {
  at:number; retry:boolean; releases:Releases|null
  storage?:Record<string,StorageObservation|string>|null
  updates:Record<string,{status:string; actions?:{tool:string; status:string}[]}>
}
type Check = {as_of:number; pool_sha256:string; machines:Record<string,Inventory>; releases:Releases|null}
type Report = {
  as_of:number; pool_sha256:string; policy:Policy|null; policy_sha256:string|null; authorized:boolean
  tools:string[]; machines:Record<string,Inventory>; current:string; source_supported:boolean
  maintaining:boolean; next_at:number|null; last:Last|null; checked?:Check; releases?:Releases|null
}
type Props = {app:App}
type Data = {report:Report; now:number}
const names:Record<string,string>={
  agy:'Antigravity',claude:'Claude Code',codex:'Codex CLI',grok:'Grok CLI',devin:'Devin CLI',
  gemini:'Gemini CLI',ollama:'Ollama',lms:'LM Studio CLI','cursor-cli':'Cursor CLI',
  'claude-desktop':'Claude Desktop','claude-duet':'Claude Duet',chatgpt:'ChatGPT','codex-app':'Codex',
  'devin-desktop':'Devin Desktop','grok-bot':'Grokbot',chrome:'Google Chrome','lm-studio':'LM Studio',cursor:'Cursor',
}
const managers:Record<string,string>={
  'homebrew-formula':'Homebrew','homebrew-cask':'Homebrew Cask',npm:'npm',app:'Desktop app',
  native:'Native',system:'System',unknown:'Unknown manager',none:'',
}
const states:Record<string,string>={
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
function count(n:number,label:string){return n+' '+label+(n===1?'':'s')}
function hostsOf(report:Report){return ['local',...Object.keys(report.machines).filter(h=>h!=='local').sort()]}
function prior(item:Inventory){return item?.scan_failed?item.previous:item}
function hostName(host:string){return host==='local'?'This computer':host}
function scopeSummary(p:Policy){
  return [p.tools.length?count(p.tools.length,'tool'):'',p.models?p.qualify?'Model checks':'Model catalog':'',
    p.news?p.improve?'Changelogs and improvements':p.news_readers?.length?'Changelog reading':'Changelogs':'',p.integrations?'Integrations':'',p.cleanup?'Cleanup':'',p.spool_desktop?'Spool CLI + Desktop':p.spool_cli?'Spool CLI':''].filter(Boolean).join(' · ')
}
function interval(hours:number){return hours===1?'Every hour':'Every '+hours+' hours'}

// A CLI policy may target a subset of the fleet. Only preselect the desktop's
// whole-fleet switch when the host set matches exactly.
function draftFor(report:Report,allIn:boolean):Maintenance{
  const p=report.policy, hosts=hostsOf(report)
  const fleet=allIn&&hosts.length>1&&hosts.length===p?.hosts.length&&hosts.every(h=>p.hosts.includes(h))
  const spoolDesktop=report.source_supported&&!!p?.spool_desktop
  return {fleet,tools:p?.tools??[],intervalHours:p?.interval_hours??6,models:!!p?.models,qualify:allIn&&!!p?.qualify,
    integrations:!!p?.integrations,cleanup:!!p?.cleanup,news:!!p?.news,newsReaders:p?.news_readers??[],keepImprove:!!p?.improve,spoolCli:!!p?.spool_cli,spoolDesktop,source:spoolDesktop&&!!p?.source}
}

function Editor({app,report,allIn,busy,cancel,save}:{app:App;report:Report;allIn:boolean;busy:boolean;cancel:()=>void;save:(p:Maintenance)=>void}){
  const [draft,set]=useState(()=>draftFor(report,allIn))
  const patch=(v:Partial<Maintenance>)=>set(prev=>({...prev,...v}))
  const hosts=hostsOf(report)
  const targets=draft.fleet?hosts:['local']
  const detected=report.tools.filter(id=>targets.some(h=>prior(report.machines[h])?.tools[id]?.current))
  const enabled=draft.tools.length>0||draft.models||draft.integrations||draft.spoolCli||draft.cleanup||draft.news
  const differentHosts=report.policy&&(targets.length!==report.policy.hosts.length||targets.some(h=>!report.policy!.hosts.includes(h)))
  return <div className="upEditor">
    <div className="upSchedule">
      <label>Check when idle<select value={draft.intervalHours} onChange={e=>patch({intervalHours:Number(e.target.value)})}>
        {Array.from({length:24},(_,i)=><option key={i} value={i+1}>{interval(i+1)}</option>)}
      </select></label>
      <CheckRow title="Include connected machines" disabled={!allIn||hosts.length<2} checked={draft.fleet}
        detail={!allIn?'Requires all-in access.':hosts.length<2?'No remote machines configured.':hosts.slice(1).join(' · ')} onChange={fleet=>patch({fleet})}/>
    </div>
    <div className="upChoices">
      <div className="upGroup">
        <h3>On approved machines</h3>
        <CheckRow title="Model catalog" detail="Refresh provider catalogs and release notes." checked={draft.models}
          onChange={models=>patch({models,qualify:models&&draft.qualify})}/>
        <CheckRow title="Qualify new models" detail={allIn?'Run verified repairs using live provider capacity.':'Requires all-in access and the model catalog.'}
          disabled={!allIn||!draft.models} checked={draft.qualify} onChange={qualify=>patch({qualify})}/>
        <CheckRow title="Changelogs" detail="Follow the official changelogs of the tools your workers use." checked={!!draft.news}
          onChange={news=>patch({news,newsReaders:news?draft.newsReaders:[]})}/>
        {draft.news&&<Reader app={app} value={draft.newsReaders??[]} set={newsReaders=>patch({newsReaders})}/>}
        {!!draft.newsReaders?.length&&report.policy?.improve&&<CheckRow title="Queue improvements" detail={'Turn what Spool should adopt into tested jobs, one at a time, using '+report.policy.improve.with.mission.split(/[\\/]/).pop()+'.'}
          checked={!!draft.keepImprove} onChange={keepImprove=>patch({keepImprove})}/>}
        <CheckRow title="Integrations" detail="Refresh connectors, plugins, MCP servers and SDKs."
          checked={draft.integrations} onChange={integrations=>patch({integrations})}/>
        <CheckRow title="Storage cleanup" detail="Remove expired Spool inventory caches and scratch files. Keep workspaces, models, logs and recovery data."
          checked={!!draft.cleanup} onChange={cleanup=>patch({cleanup})}/>
      </div>
      <div className="upGroup">
        <h3>Spool on this computer</h3>
        <CheckRow title="Update the managed CLI" detail="Install verified stable releases when idle." checked={draft.spoolCli}
          onChange={spoolCli=>patch({spoolCli,spoolDesktop:spoolCli&&draft.spoolDesktop,source:spoolCli&&draft.source})}/>
        <CheckRow title="Pair Desktop with the CLI" disabled={!report.source_supported||!draft.spoolCli} checked={draft.spoolDesktop}
          detail={report.source_supported?'Stage matching releases for a normal quit. Both installs must be registered.':'Desktop pairing requires an Apple silicon Mac.'}
          onChange={spoolDesktop=>patch({spoolDesktop,source:spoolDesktop&&draft.source})}/>
        {report.source_supported&&<CheckRow title="Build Desktop from source" disabled={!draft.spoolDesktop} checked={draft.source}
          detail="Compile attested source locally with cached dependencies and Xcode." onChange={source=>patch({source})}/>}
      </div>
    </div>
    <div className="upGroup">
      <div className="upLine">
        <h3>Provider tools <small>{draft.tools.length} selected</small></h3>
        <div className="upActions">
          <button className="link" disabled={!detected.length} onClick={()=>patch({tools:detected})}>Select installed ({detected.length})</button>
          <button className="link" disabled={!draft.tools.length} onClick={()=>patch({tools:[]})}>Clear</button>
        </div>
      </div>
      <p className="caption">Spool can update selected tools wherever they’re installed on the approved machines. Missing tools stay uninstalled.</p>
      <div className="upToolPicker">{report.tools.map(id=><label key={id}>
        <input type="checkbox" checked={draft.tools.includes(id)} onChange={e=>patch({tools:e.target.checked?[...draft.tools,id]:draft.tools.filter(t=>t!==id)})}/>
        <ToolName id={id}/>
      </label>)}</div>
    </div>
    <div className="upFooter">
      <div>
        <b>{targets.map(hostName).join(' · ')}</b>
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

function Receipt({last}:{last:Last}){
  const actions=Object.entries(last.updates).flatMap(([host,row])=>row.status==='unavailable'
    ?[{host,tool:'',status:row.status}]:(row.actions??[]).map(a=>({host,tool:a.tool,status:a.status})))
  const storage=Object.entries(last.storage??{}).map(([host,row])=>{
    if(typeof row==='string')return {host:'',status:'held',text:'Cleanup busy'}
    if('scan_failed' in row)return {host,status:'unavailable',text:'Cleanup unavailable'}
    if(row.state==='applied')return {host,status:'updated',text:bytes(row.reclaimed_bytes)+' reclaimed'}
    if(row.state==='partial')return {host,status:'held',text:bytes(row.reclaimed_bytes)+' reclaimed · Partial'}
    if(row.state==='preview'&&!row.eligible_files&&!row.truncated)return {host,status:'current',text:'Nothing to clean'}
    return {host,status:'held',text:row.truncated?'Scan incomplete':'Cleanup '+row.state}
  })
  const total=actions.length+storage.length
  if(!total)return null
  const issues=[...actions,...storage].filter(row=>!['observed','updated','current'].includes(row.status)).length
  return <details className="upReceipts">
    <summary><History size={14}/>Last run · {count(total,'result')}{issues>0&&<span className="warn">{issues} to review</span>}<ChevronDown size={14}/></summary>
    {storage.map(({host,status,text})=><div className="upLine" key={host+'/storage'}>
      <span className="inlineName">{host&&<Host name={host==='local'?null:host}/>}Storage</span>
      <State state={status} text={text}/>
    </div>)}
    {actions.map(({host,tool,status})=><div className="upLine" key={host+'/'+tool}>
      <span className="inlineName"><Host name={host==='local'?null:host}/>{tool&&<ToolName id={tool}/>}</span>
      <State state={status}/>
    </div>)}
  </details>
}

type Administration=Data&{
  app:App;
  allIn:boolean; busy:boolean; running:boolean; onSave:(p:Maintenance|null)=>void; onRun:()=>void
}
function Schedule({app,report,now,allIn,busy,running,onSave,onRun}:Administration){
  const [view,set]=useState<'edit'|'revoke'|null>(null)
  const {policy:p,authorized,last,next_at:next}=report
  const active=authorized&&p
  const open=()=>set('edit'), close=()=>set(null)
  return <section className="upScheduleBox" aria-label="Automatic maintenance">
    <div className="upLine">
      <h2 className="inlineName"><CalendarClock size={18}/>Automatic maintenance</h2>
      {running?<State state="available" text="Running"/>:active?<State state="current" text="Approved on this device"/>:
        p?<State state="held" text="Review required"/>:<State state="missing" text="Off"/>}
    </div>
    {p?<div className="upFacts">
      <div><small>Scope</small><b>{scopeSummary(p)}</b><small>{p.hosts.map(hostName).join(' · ')}</small></div>
      <div><small>Frequency</small><b>{interval(p.interval_hours)}</b></div>
      <div><small>Last run</small><b title={last?absolute(last.at):undefined}>{last?elapsed(last.at,now):'No runs'}</b></div>
      <div><small>{last?.retry?'Next retry':'Next run'}</small>
        <b title={active&&next?absolute(next):undefined}>{!active?'Off':running?'In progress':next==null?'—':next<=now?'When idle':'In '+until(next,now)}</b>
      </div>
    </div>:<p>Choose the tools and machines Spool can maintain when the factory is idle.</p>}
    {p&&!active&&<p className="upAttention">The saved policy has no approval on this device. Review the scope to enable automatic runs here.</p>}
    {active&&<p className="caption">Runs while Spool is open and the factory is idle.{p.qualify?' Model qualification uses live provider capacity.':''}{p.source?' Desktop builds use attested source.':''}</p>}
    {last?.retry&&<p className="upAttention">Part of the last run was unavailable. Spool schedules another attempt after 15 minutes.</p>}
    {last&&<Receipt last={last}/>}
    {view==='edit'?<Editor app={app} report={report} allIn={allIn} busy={busy} cancel={close} save={onSave}/>:
     view==='revoke'?<div className="upFooter">
       <p>Remove this factory’s saved policy and stop future automatic maintenance?</p>
       <div className="upActions"><button className="btn" disabled={busy} onClick={close}>Cancel</button>
         <button className="btn upDanger" disabled={busy} onClick={()=>onSave(null)}>Confirm removal</button>
       </div>
     </div>:
     <div className="upLine upControls">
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

const reasons:Record<string,string>={
  waiting_for_matching_pair:'Waiting for matching CLI and Desktop releases.',
  cli_preflight_failed:'The staged CLI could not be verified.',
  waiting_for_desktop:'Waiting for Desktop to finish installing.',
  recovery_required:'Review an interrupted installation in the CLI.',
  installer_unavailable:'Installer unavailable.',
  revision_changed:'Release changed after verification.',
}
function pairIdentity(release:Release|null,source:boolean){
  if(!release?.managed||release.pending||release.status==='error')return null
  const fromSource=release.staged?release.source:release.installed_source
  const sha=release.staged?release.staged_sha:release.installed_sha
  const version=release.staged??release.installed
  return version&&fromSource===source&&sha&&/^[a-f0-9]{40}$/.test(sha)?version+'/'+sha:null
}
function SpoolReleases({report,now}:Data){
  const {checked,last,releases,policy:p}=report
  const useLast=last?.releases&&(!checked||checked.as_of<last.at)
  const proof=useLast?last:checked
  const localState=releases??proof?.releases
  const deferred=last?.releases?.deferred
  const staged=localState&&(localState.cli?.staged||localState.desktop?.staged)
  const when=useLast?last.at:checked?.as_of
  const paired=report.authorized&&p?.spool_desktop
  const cli=localState&&pairIdentity(localState.cli,false)
  const matched=cli&&cli===pairIdentity(localState!.desktop,!!p?.source)
  const notice=paired&&staged&&(deferred==='cli_preflight_failed'?reasons[deferred]:
    !matched?reasons.waiting_for_matching_pair:'Quit normally once the factory is idle. Spool rechecks the matching releases before installation.')
  const register=localState?.cli?.managed===false||(report.source_supported&&localState?.desktop?.managed===false)
  return <section>
    <div className="sectionHead">
      <h2 className="inlineName"><Mark size={17}/>Spool releases</h2>
      <span className="secondary">Running v{report.current}{when?' · Checked '+elapsed(when,now).toLowerCase():''}</span>
    </div>
    <div className="upReleases">
      {(['cli','desktop'] as const).map(kind=>{
        const latest=proof?.releases?.[kind]
        const local=releases?.[kind]??latest
        const eligible=kind==='cli'||report.source_supported
        const authorized=report.authorized&&(kind==='cli'?p?.spool_cli:p?.spool_desktop)
        const status=local?.pending?'pending':local?.status==='error'||latest?.status==='error'?'error':local?.staged?'staged':
          latest?.status==='staged'||latest?.status==='ready'||!latest?(local?.managed?local.status:''):latest.status
        const reason=local?.reason??latest?.reason
        return <div key={kind} className="upRelease">
          <div>
            <strong>{kind==='cli'?'Command line':'Desktop'}</strong>
            <small>{!eligible?'Manual installation':local?.managed===false?'Registration required':authorized?
              (kind==='desktop'&&p?.source?'Local source build':'Automatic'):'Manual'}</small>
          </div>
          <div className="upVersion">
            {local?.installed&&<span>Installed <b>{local.installed}</b></span>}
            {local?.staged?<span className="blue">Staged <b>{local.staged}</b></span>:
             latest?.latest&&<span>Latest <b>{latest.latest}</b></span>}
            {local?.previous&&<span>Previous <b>{local.previous}</b></span>}
          </div>
          <div>
            {status?<State state={status} text={status==='pending'?'Recovery pending':undefined}/>:<span className="secondary">Not checked</span>}
            {reason&&reason!=='desktop_running'&&<small>{reasons[reason]??pretty(reason)}</small>}
          </div>
        </div>
      })}
    </div>
    {notice?<p className={matched&&deferred!=='cli_preflight_failed'?'upMessage':'upAttention'}>{notice}</p>:
      <p className="caption">{register?'Register trusted local builds with the CLI before enabling automatic Spool updates.':
        paired?'Maintenance stages matching CLI and Desktop releases for a normal quit.':
        report.authorized&&p?.spool_cli?'Run maintenance to install a verified CLI update when idle.':'Checking releases only reads versions.'}</p>}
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
  process_running:'Quit and check again',process_state_unavailable:'Could not check activity',plan_changed:'Check versions again',
  managed_installation:'Managed installation',recovery_required:'Review the previous update',unsupported_package:'Package unsupported',
  unsupported_platform:'Platform unsupported',release_unavailable:'Release check unavailable',inventory:'Check for updates',
}
function ToolInventory({report,now}:Data){
  const hosts=hostsOf(report)
  const [selected,select]=useState('local')
  const host=hosts.includes(selected)?selected:'local'
  const [filter,setFilter]=useState<Filter>('Installed')
  const item=report.machines[host], machine=prior(item), tools=machine?.tools??{}
  const failed=(h:string)=>report.machines[h]?.scan_failed||report.checked?.machines[h]?.scan_failed&&
    (prior(report.machines[h])?.observed_at??0)<=report.checked.as_of
  const selectedTools=report.policy?.hosts.includes(host)?report.policy.tools:[]
  const ids=report.tools.filter(id=>shows(tools[id],filter))
  const offers=(h:string)=>Object.values(prior(report.machines[h])?.tools??{}).filter(t=>shows(t,'Available')).length
  const seen=machine?.observed_at
  const ordering=(id:string)=>tools[id]?.state==='available'?0:shows(tools[id],'Review')?1:tools[id]?.current?2:3
  ids.sort((a,b)=>ordering(a)-ordering(b)||(names[a]??a).localeCompare(names[b]??b))
  return <section className="upInventory">
    <div className="sectionHead">
      <h2>Provider software</h2>
      {seen&&<span className="secondary" title={absolute(seen)}>Last scan · {elapsed(seen,now)}</span>}
    </div>
    <div className="upMachines" role="group" aria-label="Machines">
      {hosts.map(h=><button key={h} aria-pressed={h===host} onClick={()=>select(h)}>
        <Host name={h==='local'?null:h}/>
        {failed(h)?<AlertCircle className="warn" size={15} aria-label="Check failed"/>:
          offers(h)>0&&<span className="upOffer" aria-label={count(offers(h),'update')}>{offers(h)}</span>}
      </button>)}
    </div>
    {failed(host)&&<p className="upAttention">This machine could not be checked.{machine?' Showing earlier observations.':''}</p>}
    {!machine?<Empty icon={MonitorCog} title="No software inventory yet" body="Choose Check for updates to read installed versions and look for releases."/>:
      <>
        <div className="upLine upFilters">
          <div className="segmented" role="group" aria-label="Filter software">
            {filterLabels.map(label=><button key={label} aria-pressed={label===filter} onClick={()=>setFilter(label)}>{label}
              <span>{report.tools.filter(id=>shows(tools[id],label)).length}</span>
            </button>)}
          </div>
          <span className="secondary">{machine.platform==='macos'?'macOS':pretty(machine.platform)}</span>
        </div>
        {!ids.length?<p className="caption upNone">No tools match this filter on {host==='local'?'this computer':host}.</p>:
          <div className="tableWrap upTable"><table aria-label={'Software on '+hostName(host)}>
            <thead><tr><th>Software</th><th>Installed</th><th>Available</th><th>Status</th><th>Scope</th></tr></thead>
            <tbody>{ids.map(id=>{
              const tool=tools[id]
              const selected=selectedTools.includes(id)
              const state=tool?.state
              const extra=tool&&(advice[tool.detail]??(shows(tool,'Review')?pretty(tool.detail):null))
              const checked=tool?.observed_at
              return <tr key={id}>
                <td><ToolName id={id}/><small>{tool&&(managers[tool.manager]??tool.manager)}</small></td>
                <td className="upInstalled">{tool?.current??'—'}</td>
                <td className="upTarget"><ArrowRight size={13} aria-hidden/><span className={state==='available'?'blue':''}>{tool?.available??'—'}</span></td>
                <td className="upStatus">{tool?<State state={state}/>:<span className="secondary">Not checked</span>}
                  {extra&&<small>{extra}</small>}</td>
                <td className="upScope"><span className={selected&&report.authorized?'good':'secondary'}>
                  {selected?report.authorized?'Approved':'Selected':'Excluded'}</span>
                  {!!checked&&<small title={absolute(checked)}>{elapsed(checked,now)}</small>}
                </td>
              </tr>
            })}</tbody>
          </table></div>}
      </>}
  </section>
}

type Action='status'|'check'|'run'
const messages:Record<string,string>={
  complete:'Maintenance pass finished. Review the results below.',
  disabled:'Maintenance has been disabled.',deferred:'Deferred until active or uncertain work clears.',
  not_due:'Maintenance is not due yet.',
}
function Board({app}:Props){
  const {call,session}=app
  const [report,set]=useState<Report|null>(null)
  const [busy,start]=useState<Action|null>(null)
  const [error,fail]=useState('')
  const [message,say]=useState('')
  const sequence=useRef(0), pending=useRef(false)
  const load=useCallback(async(action:Action)=>{
    if(pending.current)return
    pending.current=true
    const request=++sequence.current
    start(action)
    if(action!=='status'){say('');fail('')}
    try{
      if(action==='run'){
        const result=await call<{status:string}>({op:'maintain',ifDue:false})
        if(request!==sequence.current)return
        say(messages[result.status]??'Maintenance needs review.')
      }
      const next=await call<Report>({op:'upkeep',refresh:action==='check'})
      if(request!==sequence.current)return
      if(next.checked&&next.checked.pool_sha256!==next.pool_sha256)throw Error('The factory changed during this check. Check again.')
      set(old=>({...next,checked:next.checked??(old?.pool_sha256===next.pool_sha256?old.checked:undefined)}))
      if(action==='check'){
        const failed=Object.values(next.checked?.machines??{}).filter(m=>m?.scan_failed).length
        say(failed?count(failed,'machine')+' could not be checked. Review the inventory below.':'Update check finished. No software was changed.')
      }
      fail('')
    }catch(e){
      if(request===sequence.current)fail(e instanceof Error?e.message:String(e))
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
  const running=busy==='run'||!!report?.maintaining
  const mismatch=!!report&&!!app.snapshot&&app.snapshot.pool_sha256!==report.pool_sha256
  const locked=!!busy||running||app.pendingOp
  return <div className="view updatesView">
    <div className="intro">
      <div><h1>Updates</h1><p>What changed upstream, and what Spool keeps current for you.</p></div>
      <button className="btn" disabled={locked||mismatch} onClick={()=>void load('check')}>
        <RefreshCw className={busy==='check'?'spin':''} size={15}/>{busy==='check'?'Checking…':'Check for updates'}
      </button>
    </div>
    {(error||mismatch)?<div className="upLine upError" role="alert"><span>{mismatch?'The factory changed. Reload its status before continuing.':error}</span>
      <button className="btn" disabled={locked} onClick={()=>void load('status')}>Retry</button></div>:
     message&&<div className="upMessage" role="status">{message}</div>}
    {!report?!error&&<Spin text="Reading maintenance settings…"/>:
      <>
        <WhatsNew app={app} locked={locked||mismatch}/>
        <Schedule app={app} key={report.policy_sha256??'none'} report={report} now={app.now} allIn={!!session?.access.allIn} busy={locked||mismatch||!!error}
          running={running} onSave={p=>void app.configureMaintenance(p)} onRun={()=>void load('run')}/>
        <SpoolReleases report={report} now={app.now}/>
        <ToolInventory report={report} now={app.now}/>
      </>}
  </div>
}

export function Updates({app}:Props){
  const ws=app.session
  if(!ws?.access.trusted)return <div className="view updatesView"><h1>Updates</h1>
    <Empty icon={ShieldCheck} title="Review factory access" body="Trust this factory to inspect software and set up maintenance on this device.">
      <button className="btn" onClick={app.requireTrust}>Review access</button>
    </Empty>
  </div>
  return <Board key={[ws.token,ws.maintenance,ws.access.allIn].join('/')} app={app}/>
}
