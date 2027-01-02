import { identityMark, workerMarks } from './brands/catalog'
import { owners, type Owner } from './layout'
import { about, blockedBy, elapsed, endOf, formatNum, jobsOf, lastUsed, limitedUntil, meterName, modelName, modeOf, modes, otherCapabilities, ownName, percent, pretty, readingValid, targetLabel, time, workerName, workerState, workOf, type Mode } from './model'
import { hostName, loginOf, nameOf, ownLogin } from './names'
import type { Reading, Snapshot, TopologyNode, TopologyReport, Uses, Worker, WorkerInfo } from './types'

// One list of all that can do work here: the workers jobs are sent to, and
// what was only found on a computer. The fleet map draws from the same rows.
export const kinds={subscription:'Subscription',cli:'CLI',api:'API key',local:'Local model',sdk:'SDK',agent:'Persistent agent',computer:'Computer'} as const
export type Kind=keyof typeof kinds
export type Left={share:number|null;text:string;at:number|null;ends?:boolean;unbegun?:boolean;title?:string;exact?:string;age?:string
  /** Only Spool counts it. It says nothing of what the account has left. */
  own?:boolean
  /** Why this number is only a previous reading. */
  old?:string}
export type ModelNow=Pick<Uses,'words'|'name'|'more'|'mark'|'model'>
export type Row={
  key:string;name:string;kind:Kind;owner:Owner;mark:string;host:string|null;tool:string;model?:string|null;detail?:string|null
  mode:Mode;state:string;until?:number|null;left?:Left
  /** What keeps it from working, or what helps, in a few words. */
  why?:string
  /** Who pays for it, and what it works with now. */
  account?:string;uses?:Uses
  /** The models of its open calls, or else the one it is set to. */
  models?:ModelNow[]
  /** A worker of this pool. Anything else is a node of the topology report. */
  worker?:string;node?:TopologyNode;disabled?:boolean;words:string[]
}

const makers:Record<string,Owner>={anthropic:'anthropic',claude:'anthropic','claude-code':'anthropic','claude-duet':'anthropic',openai:'openai',codex:'openai','chatgpt-dot':'openai',
  gemini:'google','gemini-cli':'google',antigravity:'google',grok:'xai',grokbot:'xai',xai:'xai',devin:'cognition',zai:'zai',meta:'meta',muse:'meta'}

function kindOf(w:WorkerInfo):Kind{
  if(w.kind==='local_api'||(!w.kind&&w.billing==='local'))return 'local'
  if(w.billing==='subscription')return 'subscription'
  return w.kind==='api'||w.billing==='api'||w.billing==='credit'?'api':'cli'
}
/** The program a worker drives. Two workers of one tool on one computer share it. */
export function toolOf(id:string,w:WorkerInfo&Partial<Worker>){
  if(w.target)return targetLabel(w.target)
  if(w.provider)return w.provider==='claude'?'Claude Code':nameOf(w.provider)
  return w.kind==='local_api'?'Local server':ownName(id)
}
/** A credit is gone when its window ends. A plan starts over. */
export const isCredit=(id:string,r:Reading)=>!r.reset_at||!!r.grant_check||id.endsWith('-grant')
export const readAt=(r:Reading,now:number)=>r.observed_at?'Read '+elapsed(r.observed_at,now).toLowerCase():'Counted by Spool'
/** How often something can still start. Where nobody set a limit, the engine counts down from the largest
    number that it can hold. */
export const timesLeft=(n:number,one='')=>n>2147483647?'No limit':formatNum(n)+one
/** What a group may still use of the limit that a person set for Spool. Where the limit of its maker is
    known, this one counts only once it holds all work back. */
export function ownLimit(s:Snapshot,id:string){
  const g=s.groups[id]
  // The largest number the engine can hold stands for no limit.
  if(!g||g.limit>=4294967295||g.limit<=0)return undefined
  const left=Math.max(0,g.limit-g.used),known=(w:string)=>!!s.windows[w]&&lastUsed(s.windows[w],s.as_of)!==null
  if(left&&Object.values(s.workers).some(w=>w.group===id&&w.windows.some(known)))return undefined
  return {share:left*100/g.limit,text:formatNum(left)+' of '+formatNum(g.limit)}
}
/** The tightest reading of what a worker draws from, or else the last one. Without any, the limit a person set. */
function leftOf(s:Snapshot,w:WorkerInfo,now:number):Left|undefined{
  // An old reading that ran past its end says nothing about what comes next.
  if(w.windows.some(id=>s.windows[id]?.expired&&!s.windows[id].error))return {share:0,text:'0%',at:null,title:'Its credit has ended'}
  const [read]=w.windows.flatMap(id=>{
    const r=s.windows[id],used=r?lastUsed(r,now):null
    if(used===null||r.kind==='observed'&&(!r.observed_at||r.observed_at>s.as_of))return []
    const age=readAt(r,now),old=r.doubt?'Unconfirmed':readingValid(r,now)?undefined:age
    return [{id,left:100-used,at:endOf(r),ends:isCredit(id,r),unbegun:r.unbegun,old,age}]
  }).sort((a,b)=>Number(!!a.old)-Number(!!b.old)||a.left-b.left)
  if(read)return {share:read.left,text:about(read.left),exact:percent(read.left),at:read.old?null:read.at,ends:read.ends,unbegun:read.unbegun,old:read.old,age:read.age,title:meterName(read.id)}
  if(w.windows.length)return {share:null,text:'Usage unknown',at:null,old:'No reading'}
  const own=ownLimit(s,w.group)
  return own&&{...own,own:true,at:s.groups[w.group].expires_at,ends:true,title:'Your limit for Spool'}
}

function workers(s:Snapshot,now:number):Row[]{
  return [...Object.entries(s.workers),...Object.entries(s.disabled_workers)].map(([id,w])=>{
    const on=Object.hasOwn(s.workers,id)?s.workers[id]:null
    const kind=kindOf(w),mark=workerMarks(id,w.provider??w.tool,w.model).tool??id,tool=toolOf(id,w)
    const uses=w.uses??undefined,model=uses?.words??(w.model&&modelName(w.model)),state=on?workerState(s,id,on):'Off',owner=w.billing==='local'||kind==='local'?'local':makers[identityMark(w.provider,id)??'']??'other'
    // Two calls of one agent can have two models, and none of them has to be the one it is set to.
    const own=model?{words:model,name:uses?.name??model,more:uses?.more,mark:uses?.mark,model:uses?.model??model}:undefined
    const open=jobsOf(s,id).map(j=>workOf(j,id)).filter(work=>work.end===null).map(({uses})=>uses&&typeof uses==='object'?uses:own)
    const models=[...new Map((open.length?open:[own]).flatMap(m=>m?[[m.words,m] as const]:[])).values()]
    return {key:'worker:'+id,name:workerName(id),kind,owner,mark,tool,host:hostName(w.peer),model,uses,models,account:w.account??undefined,detail:model??(on?.target?targetLabel(on.target):null),
      mode:modeOf(state),state,until:on&&state==='Limited'?limitedUntil(s,on):null,why:on?why(s,id,on)[0]:'In the pool file',left:leftOf(s,w,now),worker:id,disabled:!on,
      words:[id,w.group,w.account??'',w.model??'',uses?.model??'',...models.flatMap(m=>[m.words,m.model??'']),...on?otherCapabilities(on):[],on?.target?.accelerator??'']}
  })
}

// What the engine or a probe says, what that means, and what helps.
const reasons:[RegExp,string,string?][]=[
  // The engine says it with a path and a command. The inbox does the same with one press.
  [/^This factory was moved/,'This factory was moved','Write its new place into its pool file in the inbox.'],
  [/^collector/,'Usage could not be read','It gets no work until a check can read it.'],
  [/^missing observation/,'Usage was never read','It gets no work until the next check.'],
  [/^stale observation|^grant check/,'Last reading is too old','It gets no work until the next check.'],
  [/^disabled by provider/,'Waits for another limit'],
  [/^no eligible grant/,'No credit to use now'],
  [/^group .* paused until/,'Account paused'],
  [/^quota exhausted in window/,'Its allowance is used up'],
  [/^quota exhausted/,'Your limit for Spool is used up','That limit does not start over. The pool file sets it.'],
  [/^expired/,'Its credit has ended'],
  [/disk is full/,'Its disk is full','Compute shows what can go.'],
  [/rests until/,'Its last calls broke off','It rests for a while. Then one job tries it again.'],
  [/--allow api$/,'Each call costs money','All-in leaves it out. spool queue work --allow api uses it for one shift.'],
  [/--allow/,'Turn on all-in to use it'],
  [/server_unreachable/,'Its server does not answer','Start it, then choose Check now.'],
  [/cli_missing/,'It is not installed','Install it, then choose Check now.'],
  [/model_missing/,'Its model was not found','Load it, or name another one in the pool file.'],
  [/settings_missing/,'Its settings are missing'],
  [/workspace_invalid/,'Its folder cannot be used'],
  [/project_invalid/,'Its project cannot be used','It has to be the top folder of a Git repository with a commit.'],
  [/sandbox_missing/,'Its sandbox cannot start','On Debian and Ubuntu: sudo apt-get install bubblewrap socat. Then choose Check now.'],
  [/placeholder/,'It is not set up yet','Fill in its command in the pool file.'],
  [/worker_unavailable/,'It did not answer'],
  [/billing_mismatch/,'Its billing does not match','Correct the billing of its group in the pool file.'],
  [/target_unconfirmed|--live/,'Its computer is not confirmed','Check now asks it.'],
  [/probe_unsupported/,'It has no check'],
  [/does not understand$/,'','It goes on by itself once a new version of one of the two fits.'],
  [/inventory_unknown/,'Its models could not be listed'],
  [/probe_failed|invalid_probe/,'The last check failed','Choose Check now to try again.'],
]
/** Why a worker gets no work now: in a few words, and what helps. */
export function why(s:Snapshot,id:string,w:Worker,state=workerState(s,id,w)):[string?,string?]{
  if(state==='Working'||state==='Ready'||state==='Off')return []
  if(state==='Busy')return [w.slot_limit===1?'Its slot is in use':'All '+w.slot_limit+' slots are in use','It takes more when a call ends.']
  if(state==='Needs sign-in')return [signIn(w.provider,w.peer,ownLogin(w))]
  if(state==='Not checked')return ['Checked before use','You have nothing to do.']
  // The state follows the last probe, which can be older than what the engine says.
  const said=(state==='Offline'||state==='Unknown'?w.observation?.evidence:blockedBy(s,w))||(state==='Unverified'?'--live':'')
  return reasonOf(said)
}
function reasonOf(said:string):[string?,string?]{
  const [,text,help]=reasons.find(([sign])=>sign.test(said))??[,said?pretty(said):undefined]
  return [text||said,help]
}
/** Why an allowance has no number now. */
export const unread=(r:Reading)=>reasonOf(r.error??(r.expired?'expired':'stale observation'))[0]!
function signIn(provider?:string|null,host?:string|null,own?:string|null){
  const login=own??loginOf(provider,host)
  return login&&'Run '+login
}
/** What a report adds to the state of something that was only found. */
function noteOf(node:TopologyNode,host:string|null,now:number){
  if(node.state==='signed_out')return signIn(node.provider,host)
  if(node.state==='signed_in')return 'Signed in'
  return node.state==='stale'&&node.observed_at?'Last seen '+elapsed(node.observed_at,now).toLowerCase():undefined
}

/** What one node is to another, read from either end. */
export const ties:Record<string,[string,string]>={runs_on:['Runs on','Runs'],launched_from:['Started from','Starts'],draws_from:['Draws from','Pays for'],limited_by:['Limited by','Limits'],
  executes_in:['Works in','Gives a place to'],provided_by:['Provided by','Provides'],uses:['Uses','Used by'],reserves:['Reserves from','Reserved by'],
  installed_on:['Installed on','Has'],local_cli_on:['Installed on','Has'],possible_on:['Possible on','Could run'],available_on:['Available on','Has'],exposes:['Brings','Comes with'],
  operates:['Works through','Operated by'],reports_to:['Reports to','Leads'],member_of:['Member of','Has member'],awaiting_receipt:['Waits for','Awaited by'],
  advertises:['Offers','Offered by'],supports_handoff:['Can hand over to','Can take over from'],reported_access:['Reported access to','Reported by'],
  hosted_on:['Hosted on','Hosts'],shares_computer:['Shares a computer with','Shares a computer with'],reachable_via:['Reached through','Reaches']}

export const nodeStates:Record<string,[Mode,string]>={signed_out:['signin','Needs sign-in'],stale:['look','Not seen lately'],unverified:['look','Not confirmed'],
  disabled:['off','Off'],observed:['ready','Seen lately'],connected:['ready','Connected'],active:['working','Working'],running:['working','Working']}
/** Every node with what it is tied to, in both directions. */
export function linksOf(report:TopologyReport){
  const nodes=new Map(report.nodes.map(n=>[n.id,n]))
  const links=new Map<string,{node:TopologyNode;relation:string;out:boolean}[]>(report.nodes.map(n=>[n.id,[]]))
  for(const {from,to,relation} of report.edges){
    const a=nodes.get(from),b=nodes.get(to)
    if(!a||!b)continue
    links.get(from)!.push({node:b,relation,out:true})
    if(a!==b)links.get(to)!.push({node:a,relation,out:false})
  }
  return links
}

function found(s:Snapshot,report:TopologyReport):Row[]{
  const links=linksOf(report)
  // An SDK is tied to its computer through the tool that listed it.
  const home=(n:TopologyNode,deep=true):string|null=>{
    const all=links.get(n.id)!,host=all.find(l=>l.node.kind==='host')
    const parent=deep&&all.find(l=>l.relation==='exposes'&&!l.out)
    return host?hostName(host.node.label):parent?home(parent.node,false):null
  }
  return report.nodes.flatMap((node):Row[]=>{
    const {surface,provider=''}=node,tied=links.get(node.id)!,hosted=node.id.startsWith('computer:agent:')
    const kind=surface==='cli'||surface==='sdk'||surface==='api'||surface==='agent'||surface==='local'?surface:hosted?'computer':null
    const host=home(node)
    // A tool or key that a worker already uses is part of that worker's row.
    if(!kind||tied.some(l=>l.relation==='uses'&&l.node.kind==='worker')||
      (kind==='local'&&Object.values(s.workers).some(w=>w.provider===provider&&hostName(w.peer)===host)))return []
    const channel=tied.find(l=>l.node.kind==='channel')?.node.label
    // What an agent is called says nothing about who made it. The channel of a dot
    // or of Duet does, its provider, or the one worker it works through.
    const works=tied.filter(l=>l.out&&l.relation==='operates'&&l.node.kind==='worker')
    const maker=(channel==='dot'||channel==='duet'?identityMark(channel):identityMark(provider))??(works.length===1?identityMark(works[0].node.provider,works[0].node.id.slice(7)):null)
    const mark=kind==='agent'?maker??'':(kind==='sdk'?null:workerMarks('',provider).tool)??(provider||node.label)
    const [mode,state]=nodeStates[node.state]??['idle',kind==='agent'?'Registered':'Not in use']
    return [{key:node.id,node,kind,mode,state,why:noteOf(node,host,s.as_of),mark,host,tool:'',owner:kind==='local'?'local':hosted?'computers':makers[maker??'']??'other',
      name:kind==='api'?nameOf(provider)+' key':kind==='sdk'?nameOf(node.label)+' SDK':node.kind==='agent'||hosted?node.label:nameOf(node.label),
      detail:kind==='api'?node.label:kind==='sdk'?(node.evidence[0]?.startsWith('python')?'Python':'Node.js'):mark==='chatgpt-dot'?'Model chosen by OpenAI':channel?nameOf(channel):null,
      words:[node.label,provider,...node.evidence]}]
  })
}

/** What the engine's own map calls this thing, with a name for people. Null for what that map does not have. */
export function mapOf({id,kind,label}:Pick<TopologyNode,'id'|'kind'|'label'>):{map:string;says:string}|null{
  const name=id.slice(id.indexOf(':')+1)
  return kind==='account'?{map:id,says:label}:
    // A `computer` of this list is a hosted one or an app, and the map knows neither.
    kind==='host'?{map:'computer:'+name,says:hostName(label)}:
    kind==='worker'||kind==='agent'?{map:'agent:'+name,says:workerName(name)}:null
}

function computers(s:Snapshot,report:TopologyReport|null):Row[]{
  const seen=new Map((report?.nodes??[]).filter(n=>n.kind==='host').map(n=>[n.id.slice(5),n]))
  const all=Object.entries(s.workers),ids=new Set(['local',...all.map(([,w])=>w.peer??'local'),...seen.keys()])
  return [...ids].map(id=>{
    const node=seen.get(id),here=all.filter(([,w])=>(w.peer??'local')===id)
    const [mode,state]:[Mode,string]=here.some(([k,w])=>workerState(s,k,w)==='Working')?['working','Working']:
      id==='local'?['ready','Ready']:nodeStates[node?.state??'']??['idle','Not checked']
    const [load,threads]=node?.evidence.find(line=>line.includes('CPU'))?.split(' · ')??[]
    return {key:'host:'+id,name:hostName(node?.label??id),kind:'computer',owner:'computers',mark:'',tool:'',host:null,mode,state,why:node&&noteOf(node,null,s.as_of),node,
      detail:here.length===1?'1 agent':here.length+' agents',left:load?{share:null,text:load,title:threads,at:null}:undefined,words:[]}
  })
}

const order=Object.keys(kinds)
export function inventory(s:Snapshot,report:TopologyReport|null,now=s.as_of){
  const rows=[...workers(s,now),...report?found(s,report):[],...computers(s,report)]
  for(const r of rows)r.words=[r.name,r.tool,r.host??'',kinds[r.kind],modes[r.mode],r.state,r.detail??'',owners[r.owner],...r.words].map(w=>w.toLowerCase())
  return rows.sort((a,b)=>Number(!a.worker)-Number(!b.worker)||order.indexOf(a.kind)-order.indexOf(b.kind))
}
/** Every word must be found. One in quotes has to be a whole name, which is how the map asks. */
export function matches(row:Pick<Row,'words'>,query:string){
  return (query.toLowerCase().match(/"[^"]*"|\S+/g)??[]).every(term=>
    term.length>1&&term.startsWith('"')?row.words.includes(term.slice(1,-1)):row.words.some(w=>w.includes(term)))
}
/** The time of day when that is soon, else the day. */
export const moment=(at:number)=>at-Date.now()/1000<72000?time(at):new Date(at*1000).toLocaleDateString([],{month:'short',day:'numeric'})
export const stateOf=({state,until}:Row)=>until?state+' until '+moment(until):state
/** The state a group of rows is best described by. */
export const bestMode=(rows:Row[])=>(Object.keys(modes) as Mode[]).find(mode=>rows.some(r=>r.mode===mode))??'idle'
/** How many are in each state, in the order that matters. */
export function counts(rows:Row[],keep?:Mode|''){
  return (Object.keys(modes) as Mode[]).flatMap(mode=>{
    const same=rows.filter(r=>r.mode===mode),n=same.length
    // An idle key is not in use, an idle computer was only not checked, and
    // what waits for All-in is not off. A mix goes by the common name.
    const name=(mode==='idle'||mode==='off')&&n&&same.every(r=>r.state===same[0].state)?same[0].state:modes[mode]
    return n||mode===keep?[{mode,text:n+' '+name[0].toLowerCase()+(n===1?name:name.replace('Needs','Need')).slice(1)}]:[]
  })
}
/** "2 working, 1 ready" */
/** Each agent once for every job it has, the one that takes longest first. */
export const atWork=(s:Snapshot,rows:Row[])=>rows.flatMap(row=>jobsOf(s,row.worker!).map(job=>({key:row.worker+' '+job.id,row,job,since:job.calling?.at??job.updated_at})))
  .sort((a,b)=>a.since-b.since)
export type AtWork=ReturnType<typeof atWork>
export const tally=(rows:Row[])=>counts(rows).map(c=>c.text).join(', ')
