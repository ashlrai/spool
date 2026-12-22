import { identityMark, workerMarks } from './brands/catalog'
import { owners, type Owner } from './layout'
import { formatNum, limitedUntil, meterName, modelName, modeOf, modes, otherCapabilities, percent, pretty, targetLabel, time, usedPercent, workerName, workerState, type Mode } from './model'
import { hostName, nameOf } from './names'
import type { Snapshot, TopologyNode, TopologyReport, Worker, WorkerInfo } from './types'

// One list of all that can do work here: the workers jobs are sent to, and
// what was only found on a computer. The fleet map draws from the same rows.
export const kinds={subscription:'Subscription',cli:'CLI',api:'API key',local:'Local model',sdk:'SDK',agent:'Persistent agent',computer:'Computer'} as const
export type Kind=keyof typeof kinds
export type Left={share:number|null;text:string;at:number|null;ends?:boolean;title?:string;old?:boolean}
export type Row={
  key:string;name:string;kind:Kind;owner:Owner;mark:string;host:string|null;tool:string;model?:string|null;detail?:string|null
  mode:Mode;state:string;until?:number|null;left?:Left
  /** A worker of this pool. Anything else is a node of the topology report. */
  worker?:string;node?:TopologyNode;disabled?:boolean;words:string[]
}

const makers:Record<string,Owner>={anthropic:'anthropic',claude:'anthropic','claude-code':'anthropic',openai:'openai',codex:'openai',
  gemini:'google','gemini-cli':'google',antigravity:'google',grok:'xai',grokbot:'xai',xai:'xai',devin:'cognition',zai:'zai'}

function kindOf(w:WorkerInfo):Kind{
  if(w.kind==='local_api'||(!w.kind&&w.billing==='local'))return 'local'
  if(w.billing==='subscription')return 'subscription'
  return w.kind==='api'||w.billing==='api'||w.billing==='credit'?'api':'cli'
}
/** The program a worker drives. Two workers of one tool on one computer share it. */
function toolOf(id:string,w:WorkerInfo&Partial<Worker>){
  if(w.target)return targetLabel(w.target)
  if(w.provider)return w.provider==='claude'?'Claude Code':nameOf(w.provider)
  return w.kind==='local_api'?'Local server':workerName(id)
}
/** The tightest reading of what a worker draws from. Without one, Spool's own limit. */
function leftOf(s:Snapshot,w:WorkerInfo):Left|undefined{
  const [read]=w.windows.flatMap(id=>{
    const r=s.windows[id],used=r?usedPercent(r,s.as_of):null
    return used===null?[]:[{id,left:100-used,at:r.reset_at??r.expires_at,ends:!r.reset_at}]
  }).sort((a,b)=>a.left-b.left)
  if(read)return {share:read.left,text:percent(read.left),at:read.at,ends:read.ends,title:meterName(read.id)}
  if(w.windows.length)return {share:null,text:'No current reading',at:null,old:true}
  const g=s.groups[w.group]
  // The largest number the engine can hold stands for no limit.
  if(!g||g.limit>=4294967295||g.limit<=0)return undefined
  const left=Math.max(0,g.limit-g.used)
  return {share:left*100/g.limit,text:formatNum(left)+' of '+formatNum(g.limit),at:g.expires_at,ends:true,title:'Spool’s own limit'}
}

function workers(s:Snapshot):Row[]{
  return [...Object.entries(s.workers),...Object.entries(s.disabled_workers)].map(([id,w])=>{
    const on=Object.hasOwn(s.workers,id)?s.workers[id]:null
    const kind=kindOf(w),mark=workerMarks(id,w.provider??w.tool,w.model).tool??id,tool=toolOf(id,w)
    const model=w.model&&modelName(w.model),state=on?workerState(s,id,on):'Off',owner=w.billing==='local'||kind==='local'?'local':makers[identityMark(w.provider,id)??'']??'other'
    return {key:'worker:'+id,name:workerName(id),kind,owner,mark,tool,host:hostName(w.peer),model,detail:model??(on?.channel?'Awaiting qualification':null),
      mode:modeOf(state),state,until:on&&state==='Limited'?limitedUntil(s,on):null,left:leftOf(s,w),worker:id,disabled:!on,
      words:[id,w.group,...on?otherCapabilities(on):[],on?.target?.accelerator??'',on?.channel??'']}
  })
}

const reasons:[RegExp,string][]=[[/^(?:stale|missing) observation|^collector/,'Its usage has no current reading. It gets no work until the next check.'],
  [/^no free slots/,'All its slots are in use.'],[/^quota exhausted/,'Its allowance is used up.'],[/requires --allow/,'Turn on All-in to use it.']]
/** Why a worker gets no work now, in plain words where there are any. */
export const why=(blocked:string)=>reasons.find(([sign])=>sign.test(blocked))?.[1]??pretty(blocked)

/** What one node is to another, read from either end. */
export const ties:Record<string,[string,string]>={runs_on:['Runs on','Runs'],launched_from:['Started from','Starts'],draws_from:['Draws from','Pays for'],limited_by:['Limited by','Limits'],
  executes_in:['Works in','Gives a place to'],provided_by:['Provided by','Provides'],uses:['Uses','Used by'],qualified_for:['Qualified for','Qualified'],reserves:['Reserves from','Reserved by'],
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
    return host?host.node.label:parent?home(parent.node,false):null
  }
  return report.nodes.flatMap((node):Row[]=>{
    const {surface,provider=''}=node,tied=links.get(node.id)!,hosted=node.id.startsWith('computer:agent:')
    const kind=surface==='cli'||surface==='sdk'||surface==='api'||surface==='agent'||surface==='local'?surface:hosted?'computer':null
    const host=home(node)
    // A tool or key that a worker already uses is part of that worker's row.
    if(!kind||tied.some(l=>l.relation==='uses'&&l.node.kind==='worker')||
      (kind==='local'&&Object.values(s.workers).some(w=>w.provider===provider&&hostName(w.peer)===host)))return []
    const channel=tied.find(l=>l.node.kind==='channel')?.node.label
    // What an agent is called says nothing about who made it. Its provider
    // does, or the one worker it works through.
    const works=tied.filter(l=>l.out&&l.relation==='operates'&&l.node.kind==='worker')
    const maker=identityMark(provider)??(works.length===1?identityMark(works[0].node.provider,works[0].node.id.slice(7)):null)
    const mark=kind==='agent'?maker??'':(kind==='sdk'?null:workerMarks('',provider).tool)??(provider||node.label)
    const [mode,state]=nodeStates[node.state]??['idle',kind==='agent'?'Registered':'Not in use']
    return [{key:node.id,node,kind,mode,state,mark,host,tool:'',owner:kind==='local'?'local':hosted?'computers':makers[maker??'']??'other',
      name:kind==='api'?nameOf(provider)+' key':kind==='sdk'?nameOf(node.label)+' SDK':node.kind==='agent'||hosted?node.label:nameOf(node.label),
      detail:kind==='api'?node.label:kind==='sdk'?(node.evidence[0]?.startsWith('python')?'Python':'Node.js'):channel?nameOf(channel):null,
      words:[node.label,provider,...node.evidence]}]
  })
}

function computers(s:Snapshot,report:TopologyReport|null):Row[]{
  const seen=new Map((report?.nodes??[]).filter(n=>n.kind==='host').map(n=>[n.id.slice(5),n]))
  const all=Object.entries(s.workers),ids=new Set(['local',...all.map(([,w])=>w.peer??'local'),...seen.keys()])
  return [...ids].map(id=>{
    const node=seen.get(id),here=all.filter(([,w])=>(w.peer??'local')===id)
    const [mode,state]:[Mode,string]=here.some(([k,w])=>workerState(s,k,w)==='Working')?['working','Working']:
      id==='local'?['ready','Ready']:nodeStates[node?.state??'']??['idle','Not checked']
    const [load,threads]=node?.evidence.find(line=>line.includes('CPU'))?.split(' · ')??[]
    return {key:'host:'+id,name:node?.label??hostName(id),kind:'computer',owner:'computers',mark:'',tool:'',host:null,mode,state,node,
      detail:here.length===1?'1 agent':here.length+' agents',left:load?{share:null,text:load,title:threads,at:null}:undefined,words:[]}
  })
}

const order=Object.keys(kinds)
export function inventory(s:Snapshot,report:TopologyReport|null){
  const rows=[...workers(s),...report?found(s,report):[],...computers(s,report)]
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
/** "2 working, 1 ready", in the order that matters. */
export function tally(rows:Row[]){
  return (Object.keys(modes) as Mode[]).flatMap(mode=>{
    const same=rows.filter(r=>r.mode===mode),n=same.length
    // An idle key is not in use. An idle computer only has not been checked.
    const name=mode==='idle'&&same.every(r=>r.state===same[0].state)?same[0]?.state:modes[mode]
    return n?[n+' '+(n===1?name:name.replace('Needs','Need')).toLowerCase()]:[]
  }).join(', ')
}
