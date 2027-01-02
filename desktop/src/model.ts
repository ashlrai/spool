import agents from '../../adapters/agents.json' with { type:'json' }
import names from './labels.json' with { type:'json' }
import { waits } from './changed'
import type { ExecutionTarget, Job, Page, Reading, Snapshot, Uses, Work, Worker } from './types'

// The item in the menu bar reads the same files, so both use the same names.
/** What the agents of the table are called. Those with workers of our own are in labels.json. */
export const connectable=Object.fromEntries(agents.flatMap(a=>'kind' in a?[[a.id,a.name]]:[])) as Record<string,string>
const {meters:labels,...own}: Record<string,Record<string,string>> = names
const providers={...own.workers,...connectable}
// Characters that turn the text direction can make a line read as something else.
export function plain(text:string){return text.replace(/[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g,'\ufffd')}
/** The exact arguments, with quotes where the parts would not be clear. */
export const commandLine=(argv:string[])=>plain(argv.map(arg=>/^[\w@%+=:,./-]+$/.test(arg)?arg:JSON.stringify(arg)).join(' '))
export function pretty(id:string){return id.replace(/[_-]/g,' ').replace(/^./,s=>s.toUpperCase())}
// What the engine says that each agent works with. It is learned with every
// snapshot, so an agent has the same name in every view.
let known=new Map<string,Uses|null|undefined>(),from:Snapshot|null=null
export function learnNames(s:Snapshot|null){
  if(s===from)return
  from=s
  known=new Map(Object.entries({...s?.disabled_workers,...s?.workers}).map(([id,w])=>[id,w.uses]))
}
export const usesOf=(id:string)=>known.get(id)??undefined
/** What an agent works with. Without that, its own name has to tell it from the others of its account. */
export function worksWith(id:string,account?:string|null){
  const uses=usesOf(id),own=workerName(id)
  return uses?.title??(!uses?own:account?.startsWith(own)?uses.name:own+', model not known yet')
}
const effortWord=(effort:string)=>effort==='xhigh'||effort==='extra_high'||effort==='extra-high'?'extra high':effort==='none'?'without thinking':effort
/** Where the thinking level comes from, for a tooltip. The first line of a tip is the name. */
export function effortSays(id:string,tool?:string|null){
  const uses=usesOf(id),effort=uses?.effort
  if(!effort)return
  const word=effortWord(effort),of=tool==='Claude'||tool==='GLM'?'Claude Code':tool==='Grok'?'Grok Build':tool||'the tool'
  switch(uses.from?.effort){
    case 'command':return word+', given with --effort'
    case 'settings':return word+', from the settings of '+of
    case 'default':return word+', the default of '+of
    case 'list':return word+', from the list of '+of
    case 'tool':return word+', as the tool said'
    case null:case undefined:return word
    default:{const never:never=uses.from.effort;return never}
  }
}
/** The name of a worker, and where its thinking level comes from. */
export function workerTitle(id:string,tool?:string|null){
  const name=calledOn(id)?id:workerName(id),says=effortSays(id,tool)
  return says?name+'\n'+says:name
}
/** Who an agent on GitHub says it is: behind its account, as in "@somebody dot", or in front of its branch, as in "dot/spool-12". */
export const calledOn=(id:string)=>id.startsWith('@')?id.split(' ')[1]:/^(.+?)\//.exec(id)?.[1]
/** The name of a tool, a maker or a group, and of an agent in its pool. Several of one kind say which they are: "devin-air" is Devin Air, and "studio-qwen" is Qwen Studio. */
export function ownName(id:string){
  if(Object.hasOwn(providers,id))return providers[id]
  const said=calledOn(id)
  if(said)return ownName(said)
  // Somebody on GitHub can have the name of an agent in theirs.
  if(id.startsWith('@'))return id
  const words=id.split('-'),of=(kind:string,own:string[])=>own.join('')&&Object.hasOwn(providers,kind)&&providers[kind]+' '+pretty(own.join('-'))
  return of(words[0],words.slice(1))||of(words[words.length-1],words.slice(0,-1))||id
}
/** An agent is called by its model, in full, as soon as that is known. */
export const workerName=(id:string)=>usesOf(id)?.title??ownName(id)
/** The model that did a call or a job, which can be another one than its agent has now. An open call that
 * names none follows its agent. One that is over and names none is from before Spool wrote that down. Then
 * only the family is told, since nobody knows how hard it thought. */
export function modelOf(id:string,{uses,end}:Work):{name:string;mark?:string|null;model?:string|null;now?:boolean}|undefined{
  const now=usesOf(id),said:Pick<Uses,'words'|'mark'|'model'>|null|undefined=typeof uses==='string'?{words:uses}:uses
  if(said?.words&&said.words!==now?.words)return {name:plain(said.words),mark:said.mark,model:said.model&&plain(said.model)}
  if(!now||!now.title&&!now.exact)return
  return said?.words||end===null?{name:now.title??now.words,mark:now.mark,model:now.model,now:true}:{name:now.name,mark:now.mark}
}
/** Who did a call or a job, by the model that did it. */
export const workName=(id:string,work:Work)=>modelOf(id,work)?.name??ownName(id)
/** What an agent of a job does right now, or else what its writer answered with last. A session picks its model where it runs. */
export function workOf(j:Job,id:string):Work{
  if(j.away)return {}
  const uses=j.calling?.uses
  return j.calling?.workers.includes(id)?{uses:uses&&Object.hasOwn(uses,id)?uses[id]:undefined,end:null}:{uses:j.writer===id?j.uses:undefined}
}
/** What several names have in common from their start: "Gemini 4 Neon" of its high and its low. */
export function shared(names:string[]){
  const [first,...rest]=names.map(name=>name.split(' ')),end=first.findIndex((word,i)=>rest.some(words=>words[i]!==word))
  return (end<0?first:first.slice(0,end)).join(' ')
}
/** A sentence from Spool, with each agent called by the name the app shows. */
export function named(text:string,s:Snapshot){
  return text.replace(/[\w-]+/g,id=>Object.hasOwn(s.workers,id)||Object.hasOwn(s.actions,id)?workerName(id):id)
}
/** Whose limit it is, and which of its limits. labels.json has a dot between them. */
export const meterParts=(id:string)=>(Object.hasOwn(labels,id)?labels[id]:id).split(' · ')
export const meterName=(id:string)=>meterParts(id).join(' ')
export function displayName({name}:{name:string}){return name==='pool'?'My factory': /-\d{16,}$/.test(name)?'Practice factory':name}
export function shortId(id:string){return id.replace(/([a-f0-9]{8})[a-f0-9]{25,}/g,'$1…')}
const plainName=(id:string)=>id.startsWith('find-')?'Repair '+id.slice(5,13):id.startsWith('community-')?'Community '+id.slice(10):shortId(id)
/** A job of the improvement loop has an ID of its kind, the loop, the area and a number. The usual loop
 * is called main, which says nothing. A new kind of job goes in front. */
const ownJob=/^(improve|judge)-(?:main-)?(.+?)-(\d+(?:-r\d+)?)$/
/** What a person calls a job. The number that tells it from the last one of its kind stands beside that. */
export function jobName(id:string){const own=ownJob.exec(id);return own?pretty(own[1]+' '+own[2]):plainName(id)}
/** What the loop asks a second agent about a change is a job too, and changes nothing. */
export const isVerdict=({id}:Job)=>ownJob.exec(id)?.[1]==='judge'
export const jobNumber=(id:string)=>ownJob.exec(id)?.[3]??''
/** Both, where a line of text is all there is. */
export const jobTitle=(id:string)=>(jobName(id)+' '+jobNumber(id)).trim()
/** A free name for the job that makes this change again, such as parser-42-r2. */
export function revisionId(id:string,jobs:Job[]){
  const name=plainName(id).toLowerCase().replace(/[^a-z0-9_]+/g,'-').replace(/(-r\d+|-)$/,'').slice(0,88)
  let n=2
  while(jobs.some(j=>j.id===name+'-r'+n))n++
  return name+'-r'+n
}
/** The job of a run, or what the run is if it has none. */
export const runJob=(run:string)=>run.startsWith('q-')?run.slice(2):run.startsWith('lead')?'Leader chat':run
export const runName=(run:string)=>jobTitle(runJob(run))
export function formatNum(n:number){return n.toLocaleString('en-US')}
export function count(n:number,noun:string,many=noun+'s'){return formatNum(n)+' '+(n===1?noun:many)}
/** Dollars, with cents only where they matter. The engine counts in millionths. */
export function usd(micro:number){
  const n=micro/1e6, digits=n>=100||!n?0:2
  return n>0&&n<.01?'<$0.01':'$'+n.toLocaleString('en-US',{minimumFractionDigits:digits,maximumFractionDigits:digits})
}
export function duration(seconds:number):string{
  const n=Math.max(0,Math.floor(seconds))
  if(n>=86400)return Math.floor(n/86400)+'d '+Math.floor(n%86400/3600)+'h'
  if(n>=3600)return Math.floor(n/3600)+'h '+Math.floor(n%3600/60)+'m'
  if(n>=60)return Math.floor(n/60)+'m'
  return n+'s'
}
export function ms(n:number|null){
  if(n==null)return '—'
  if(n<1000)return formatNum(n)+' ms'
  if(n<60_000)return Number((n/1000).toFixed(1))+' s'
  if(n>=3_600_000)return duration(n/1000)
  const seconds=Math.round(n/1000)
  return Math.floor(seconds/60)+'m'+(seconds%60?' '+seconds%60+'s':'')
}
export function elapsed(at:number,now:number){return now-at<5?'Just now':duration(now-at)+' ago'}
export function absolute(at:number|null){return at ? new Date(at*1000).toLocaleString():'Unknown'}
/** Says many times of day. Making this takes as long as using it a hundred times. */
export function clock(){
  const {format}=new Intl.DateTimeFormat([],{hour:'2-digit',minute:'2-digit'})
  return (at:number)=>format(at*1000)
}
export const time=(at:number)=>clock()(at)
/** The same for what can be of another day. */
export const when=(at:number,now:number)=>{
  const day=(s:number)=>new Date(s*1000).toDateString()
  return (day(at)===day(now)?'':new Date(at*1000).toLocaleDateString([],{day:'numeric',month:'short'})+', ')+time(at)
}
export function until(at:number|null,now:number){return at==null?'—':at<=now?'Due':duration(at-now)}
export function readingValid(r:Reading,now:number){
  return !r.error&&!r.expired&&[r.valid_until,r.reset_at,r.expires_at].every(t=>t==null || t>now)
}
/** When it starts over or ends. One that nobody began has no end yet, whatever its reading names. */
export const endOf=(r:Reading)=>r.unbegun?null:r.reset_at??r.expires_at
/** What was used when it was last read, however long ago. A credit that has ended says nothing. */
export function lastUsed(r:Reading,now:number):number|null{
  if(r.expires_at!=null&&r.expires_at<=now)return null
  if(r.observed_remaining_bps!=null)return (10000-r.observed_remaining_bps)/100
  return r.kind!=='observed'&&r.used!=null&&r.limit>0?Math.min(100,r.used*100/r.limit):null
}
export function percent(value:number|null){
  if(value===null)return '—'
  if(value>0 && value<0.01)return '<0.01%'
  if(value<100 && value>99.99)return '>99.99%'
  return value.toLocaleString('en-US',{maximumFractionDigits:2})+'%'
}
/** What is left, for a glance. The exact number stands in the details. */
export function about(left:number){return left>0&&left<.1?'<0.1%':Number(left.toFixed(left<10?1:0))+'%'}
/** A step of a plan, a find and a message of a team are approved for one version of the pool.
 * Any other job that is not over goes on after an edit. */
export const ofPool=(s:Snapshot,j:Job)=>j.pool_sha256===s.pool_sha256||
  !(j.plan||j.grant_sha256||j.team_sha256)&&[...waits,'running','held'].includes(j.status)
export function currentJobs(s:Snapshot){
  return s.queue.jobs.filter(j=>ofPool(s,j))
}
/** The jobs of the queue, and what sessions do on their makers' own computers. */
export const allWork=(s:Snapshot)=>[...s.queue.jobs,...s.queue.away??[]]
/** How much of it goes on. The queue counts only its own. */
export const countAtWork=(s:Snapshot)=>(s.queue.counts.running??0)+(s.queue.away??[]).filter(j=>j.status==='running').length
const found=new WeakMap<Snapshot,Map<string,Job[]>>()
/** Every agent asks, so group running jobs once per snapshot, in queue order. */
function runningJobs(s:Snapshot){
  const saved=found.get(s)
  if(saved)return saved
  const jobs=new Map<string,Job[]>()
  for(const j of [...currentJobs(s),...s.queue.away??[]]){
    if(j.status!=='running')continue
    const ids=new Set(j.calling?j.calling.workers:[j.writer])
    if(!j.calling&&!j.writer&&j.action)ids.add(s.actions[j.action]?.writer)
    for(const id of ids){
      if(id==null)continue
      const list=jobs.get(id)
      if(list)list.push(j)
      else jobs.set(id,[j])
    }
  }
  found.set(s,jobs)
  return jobs
}
/** The jobs an agent works on. An open call names its agents. Between calls, while checks run,
 * a job still belongs to its last writer, or to the one its route starts with. */
export function jobsOf(s:Snapshot,id:string){
  return runningJobs(s).get(id)?.slice()??[]
}
export function recent(rows:Job[]){return [...rows].sort((a,b)=>b.updated_at-a.updated_at||b.submitted_ns-a.submitted_ns)}
export { ended, waits } from './changed'
export function jobState(state:string){
  if(state==='verified')return 'good'
  if(['paused','held','uncertain','blocked','interrupted'].includes(state))return 'warn'
  if(['failed','abandoned'].includes(state))return 'bad'
  if(state==='running'||state==='queued')return 'blue'
  return 'dim'
}
/** One that goes on until somebody stops it also counts while its next shift is about to begin. */
export const running=(s:Snapshot)=>s.queue.consumer_active||!!s.queue.kept
/** Why such a queue cannot do its work now, though it is tried again and again. */
export const failing=({queue:q}:Snapshot)=>q.consumer_active?null:q.kept?.error
/** What such a queue says while it is the turn of another computer. */
export const elsewhere=({queue:q}:Snapshot)=>q.consumer_active?undefined:q.kept?.waits
/** Nobody takes a job that was approved for the pool as it was. */
export const outdated=(s:Snapshot,j:Job)=>!ofPool(s,j)&&[...waits,'held'].includes(j.status)
/** Whether a person has to settle this job. */
export const toReview=(s:Snapshot,j:Job)=>j.status==='held'||outdated(s,j)
const answers:Record<string,string>={
  no_new_change:'The last answer was the earlier change again, or none.',
  earlier_patch_did_not_fit:'The last agent had no room for the earlier change and got only your comment.',
}
export const sizeHeading='Input too large on every considered route',splitAdvice='Split into smaller jobs with the same checks.'
type InputSize={role:string;bytes:number;limit:number}
/** What became of a job that is too large stands last, in a fixed sentence of queue/split.rs. */
const lastLine=(j:Job)=>typeof j.why==='string'?j.why.split(/\r?\n/).at(-1)!:''
const splitInto=(j:Job)=>/^Split into ((?:[1-9]\d* )?smaller jobs) with the same checks\.$/.exec(lastLine(j))?.[1]
/** Match the fixed note in engine::compact_input_size, alone or on line two of the full receipt.
 * The lines after it can contain private worker details. Never copy them to the page.
 * One that Spool has split keeps the note, but no longer waits for a larger route. */
export function inputSizes(j:Job):InputSize[]|undefined{
  if(j.status!=='blocked'||j.reason!=='no_eligible_route'||j.cancels||j.away||typeof j.why!=='string'||splitInto(j))return
  const [first,second]=j.why.split(/\r?\n/,2)
  const line=first==='Nobody can take this job now.'?second:j.why
  const start=sizeHeading+': ',end='. '+splitAdvice
  if(!line?.startsWith(start)||!line.endsWith(end))return
  const sizes:InputSize[]=[]
  for(const part of line.slice(start.length,-end.length).split('; ',3)){
    const match=/^(reader|writer) minimum request ([1-9]\d*) bytes, largest rejected limit ([1-9]\d*) bytes$/.exec(part)
    if(!match)return
    const role=match[1],bytes=Number(match[2]),limit=Number(match[3])
    if(!Number.isSafeInteger(bytes)||!Number.isSafeInteger(limit)||bytes<=limit||sizes.some(s=>s.role===role))return
    sizes.push({role,bytes,limit})
  }
  return sizes
}
/** A rejection from an earlier check is never a reason to choose an agent. */
export function assignmentWhy(s:Snapshot,j:Job){
  const why=j.why
  return typeof why==='string'&&j.reason!=='no_eligible_route'&&!why.startsWith('Nobody can take this job now.')&&!why.startsWith(sizeHeading)?named(why,s):''
}
/** One job's measurements, as recorded at the last route check. */
function routeSays(j:Job){
  const into=splitInto(j),sizes=inputSizes(j),unpaid=/^Its budget of \d+ does not pay for \d+ smaller jobs\.$/.exec(lastLine(j))??[]
  if(into)return 'It was too large for every considered route, so Spool split it into '+into+'. It passes once its own checks pass on their changes together.'
  if(!sizes)return 'No route qualified for this job. The specific reason is unknown.'
  return [sizeHeading+'.',...sizes.map(({role,bytes,limit})=>pretty(role)+' minimum request '+formatNum(bytes)+
    ' bytes, largest rejected limit '+formatNum(limit)+' bytes.'),splitAdvice,...unpaid].join(' ')
}
/** A queue read can be up to thirty seconds apart from the next one. */
export function staleQueue(s:Snapshot,error:string){
  const now=Math.floor(Date.now()/1000)
  return !!error||!Number.isSafeInteger(s.as_of)||s.as_of<=0||s.as_of>now||now-s.as_of>=30
}
/** What the state of a job means and what to do about it. */
export function jobSays(s:Snapshot,j:Job){
  if(j.away)return j.away.status
  if(j.cancels)return 'It is cancelled once its agent has ended.'
  if(outdated(s,j))return 'It was approved for the pool as it was, so nobody takes it.'+(j.pending?'':' Cancel it, and approve it again if you still want it.')
  if(j.status==='paused'&&j.reason==='disk_full')return 'The disk was full when its check failed. Its answer is kept, and is checked again once there is room.'
  const {paused,hold}=s.queue,on=running(s)
  const again=paused?'It goes on when you allow new work.':on?'It goes on by itself.':'It goes on when you run the queue.'
  switch(j.status){
    case 'queued':return paused?'It starts when you allow new work.':hold&&hold.until>s.as_of?'It starts after the update, in '+until(hold.until,s.as_of)+' at the latest.':!on?'It starts when you run the queue.':assignmentWhy(s,j)||'It waits for its turn.'
    case 'paused':return j.reason==='requires_original_mode'?'It began with other permissions and goes on only with those. Your inbox on Home says with which, or cancel it.':(j.reason==='checkpoint_requested'?'You stopped the queue. ':j.reason==='signed_out'?'An agent that could go on with it is signed out. ':'No account has room for it now. ')+again
    case 'blocked':return j.reason==='disk_full'?'The computers that could take it have no space left. It goes on once there is room.'
      :j.reason==='no_agent_allowed'?'Nobody who is on may do it. Home says what would help.'
      :j.reason==='signed_out'?'An agent that could take it is signed out. Sign in to it again under Connections.'
      :j.reason==='other_computer'?'What its check needs is only on the other computer, so it goes on there.'
      :j.reason==='plan_unreadable'?'A file of its plan is gone or damaged. Put it back as it was. '+again
      :j.reason==='waiting_for_capacity'?'No account has room for it now. '+again
      :j.reason==='waits_for_jobs'||j.reason==='changes_do_not_fit'?j.why||'It starts once other jobs have passed.'
      :j.reason==='no_eligible_route'?routeSays(j):'This job was blocked. The reason is unknown.'
    case 'held':return j.reason==='asked'?'Its agent asked you something. Answer on Home, and it goes on.'
      :j.reason==='input_changed'?(j.why||'A file it names changed after it was added.')+' Put it back and try again, or cancel this job and add it anew.'
      :j.reason==='lost_calls'?'The calls to its agents broke off. It goes on when an agent answers again'+(on&&!paused&&(j.until??0)>s.as_of?', or in '+until(j.until!,s.as_of)+'.':'.')
      :j.reason==='checkpoint_mismatch'?'What was saved of its work does not fit together any more. Try it again, or cancel it and add it anew.'
      :'The check itself broke. Repair it, then try again.'
    case 'uncertain':return 'An agent call broke off'+(j.pending?', and the agent may still work. ':'. ')+(j.pending&&!j.until?'':
      on&&!paused&&(j.until??0)>s.as_of?'It goes on by itself in '+until(j.until!,s.as_of)+' at the latest.':again)
    case 'interrupted':return 'The queue stopped in the middle. '+again
    case 'failed':return (answers[j.reason??'']??'No attempt passed the check, or its budget is used up.')
      +' Read its trace, then add it again with a clearer goal or a larger budget.'
    case 'already_passing':return 'The check passed before anyone started. Write a check that fails without the change.'
    case 'unanswered':return 'No agent gave an answer that could be used.'
    case 'abandoned':return 'A call broke off, and somebody gave the job up. Add it again if you still want it.'
    case 'verified':return answers[j.reason??'']??''
  }
  return ''
}
/** Why jobs wait, as it follows "3 wait". For the one agent they wait for it also says when that should have the first one done. */
export type Wait={says:string;worker?:string;first?:{seconds:number;text:string};jobs:Job[];route?:boolean;sizes?:InputSize[]}
function waitsFor(s:Snapshot,j:Job):Omit<Wait,'jobs'>{
  if(j.cancels)return {says:'for cancellation'}
  if(j.status==='paused'&&j.reason==='disk_full')return {says:'for space on a computer'}
  switch(j.status){
    case 'paused':return {says:j.reason==='checkpoint_requested'?'since you stopped the queue':j.reason==='requires_original_mode'?'for the permissions they began with':j.reason==='signed_out'?'for you to sign in':'for room on an account'}
    case 'blocked':{
      if(j.reason==='no_eligible_route'){
        if(splitInto(j))return {says:'for smaller jobs to pass'}
        if(j.pool_sha256!==s.pool_sha256)return {says:'for a route check in this pool',route:true}
        const sizes=inputSizes(j)
        return {says:sizes?'because the input is too large':'because no route qualified',route:true,sizes}
      }
      return {says:j.reason==='disk_full'?'for space on a computer':j.reason==='signed_out'?'for you to sign in':j.reason==='waiting_for_capacity'?'for room on an account':j.reason==='other_computer'?'for the other computer':j.reason==='plan_unreadable'?'for a file of their plan':j.reason==='waits_for_jobs'?'for other jobs to pass':j.reason==='changes_do_not_fit'?'for changes that go together':
        j.reason==='no_agent_allowed'?'for an agent that may do this work':'for an unknown reason'}
    }
    // Nothing broke off there. Its provider has only not said yet that it began.
    case 'uncertain':return {says:j.away?'for a cloud session to start':'since a call broke off'}
    case 'interrupted':return {says:'since the queue stopped in the middle'}
  }
  if(s.queue.paused||!running(s))return {says:s.queue.paused?'until you allow new work':'until the queue runs'}
  const why=typeof j.why==='string'?j.why:''
  const [,id,text,n,unit]=/^Waits for ([\w-]+), .*? in about ((\d+) (\w+))/.exec(why)??[], worker=s.actions[id]?.writer??id
  return id?{says:'for '+workerName(worker),worker,first:{text,seconds:unit==='min'?+n*60:unit==='s'?+n:0}}:{says:why.startsWith('Everyone')?'for an agent with room':'in line'}
}
/** The jobs that go on by themselves, by what they wait for: the most first, and among each the next one first. */
export function waiting(s:Snapshot,jobs:Job[]):Wait[]{
  const all=new Map<string,Wait>()
  for(const j of jobs.filter(j=>waits.includes(j.status)&&!toReview(s,j)).sort((a,b)=>b.priority-a.priority||a.submitted_ns-b.submitted_ns)){
    const why=waitsFor(s,j),wait=all.get(why.says)
    if(!wait){all.set(why.says,{...why,jobs:[j]});continue}
    if(why.first&&why.first.seconds<wait.first!.seconds)wait.first=why.first
    if(why.sizes)wait.sizes!.push(...why.sizes)
    wait.jobs.push(j)
  }
  return [...all.values()].sort((a,b)=>b.jobs.length-a.jobs.length)
}
/** The name of a model. One that is a folder on this computer is called like that folder. */
export function modelName(id:string){
  if(!/^(?:[/~]|[A-Z]:\\)/i.test(id))return id
  const path=id.split(/[/\\]/).filter(Boolean)
  // Hugging Face keeps each version in a folder that only has the name of a commit.
  return path.find(p=>p.startsWith('models--'))?.replace(/^models--(?:.+?--)?/,'')??path.pop()??id
}
const targetKinds={hosted_session:'hosted session',vm:'VM',serverless:'serverless',computer:'computer use'}
export function targetLabel(target:ExecutionTarget){
  const provider=Object.hasOwn(providers,target.provider)?providers[target.provider]:pretty(target.provider)
  return provider+' '+targetKinds[target.kind]+(target.accelerator?' · '+target.accelerator:'')
}
export function otherCapabilities(w:Worker){
  return w.capabilities.filter(c=>c!==w.target?.accelerator)
}
// The engine checks the exact target and billing class before accepting
// worker_ready. Cached CLI observations can outlive its 30 second probe.
export function targetReady(s:Snapshot,w:Worker){
  const o=w.observation
  const now=Math.floor(Date.now()/1000)
  return !!w.target&&s.live&&w.probe&&w.state==='ready'&&!w.blocked&&
    o?.state==='available'&&o.evidence==='worker_ready'&&
    o.checked_at<=s.as_of&&s.as_of<=now&&now-o.checked_at<30
}
/** What keeps a worker from new calls, in the words of the engine. What was used up stays so
    until it starts over, also when nothing could read it since. */
export function blockedBy(s:Snapshot,w:Worker){
  const spent=/^(?:stale observation|collector unavailable) for/.test(w.blocked??'')&&
    w.windows.find(id=>s.windows[id]?.observed_remaining_bps===0&&!s.windows[id].expired)
  return spent?'quota exhausted in window '+spent:w.blocked??''
}
export function workerState(s:Snapshot,id:string,w:Worker){
  return jobsOf(s,id).length?'Working':stateForMore(s,w)
}
/** Whether it can take one more call, whatever it works on now. */
export function stateForMore(s:Snapshot,w:Worker){
  if(w.off)return 'Off'
  const why=blockedBy(s,w)
  // All-in never covers an API that is paid for each call.
  if(why.includes('requires --allow'))return why.endsWith(' api')?'Not allowed':'Needs all-in'
  if(w.signed_out||w.observation?.evidence==='signed_out'||why.includes('(signed_out)'))return 'Needs sign-in'
  if(why.includes('no free slots'))return 'Busy'
  if(/^(?:quota exhausted|expired|group .* paused until)/.test(why))return 'Limited'
  if(w.observation?.state==='unavailable')return 'Offline'
  if(w.observation?.state==='unknown')return 'Unknown'
  const late=/^(?:missing|stale) observation for (\S+)/.exec(why)
  // With all-in, a shift reads what it needs before it starts an agent.
  if(late)return s.all_in&&s.windows[late[1]]?.reads?'Not checked':'No reading'
  if(why&&!why.includes('requires --live'))return why.startsWith('collector')?'No reading':'Blocked'
  // The loop asks the maker of a session by itself, right before it starts one.
  if(w.target&&!targetReady(s,w))return w.target.kind==='hosted_session'?'Not checked':'Unverified'
  return 'Ready'
}
/** The latest known deadline of the worker's blocking limits, not a promise of fresh usage. */
export function limitedUntil(s:Snapshot,w:Worker){
  const why=blockedBy(s,w),id=/^quota exhausted in window (\S+)$/.exec(why)?.[1],paused=/^group .* paused until /.test(why)
  if(!id&&!paused)return null
  const now=s.as_of,group=s.groups[w.group],future=(at:number|null|undefined):at is number=>typeof at==='number'&&Number.isSafeInteger(at)&&at>now
  let until=future(group?.paused_until)?group.paused_until:null,ends=group?.expires_at??Infinity
  if(paused&&until===null||group&&group.limit-group.used<w.units)return null
  // The worker's windows already contain its account and own limits. Never use another model's windows.
  for(const key of new Set([...w.windows,...id?[id]:[]])){
    const r=s.windows[key]
    if(!r||r.expired||r.doubt)return null
    ends=Math.min(ends,r.expires_at??Infinity)
    const seen=r.kind!=='observed'||typeof r.observed_at==='number'&&r.observed_at>0&&r.observed_at<=now
    const current=seen&&readingValid(r,now)&&r.used!=null&&Number.isSafeInteger(r.remaining)&&r.remaining>=0
    // A previously read zero stays used up until its recorded reset, even if the reading is old.
    const oldEmpty=seen&&r.kind==='observed'&&r.observed_remaining_bps===0&&(!r.error||/^(stale observation|collector unavailable)/.test(r.error))
    if(!current&&!oldEmpty)return null
    if(current&&r.remaining>=w.units){if(key===id)return null;continue}
    // Expiry is not a refill, and a rolling window's first release may not fund a larger call.
    if(!future(r.reset_at)||r.limit<w.units||r.kind==='expires'||'credit' in r||r.kind==='rolling'&&w.units-r.remaining>1)return null
    until=Math.max(until??0,r.reset_at)
  }
  return until!==null&&until<ends?until:null
}
/** What the state of an agent, a key or a computer comes down to, best first. */
export const modes={working:'Working',ready:'Ready',busy:'Busy',unread:'Not checked',limited:'Limited',signin:'Needs sign-in',look:'Needs a look',idle:'Not in use',off:'Off'} as const
export type Mode=keyof typeof modes
export const tones:Record<Mode,string>={working:'blue',ready:'good',busy:'dim',unread:'dim',limited:'warn',signin:'warn',look:'warn',idle:'dim',off:'dim'}
const states:Record<string,Mode>={Working:'working',Busy:'busy',Ready:'ready','Not checked':'unread',Limited:'limited','Needs sign-in':'signin',Configured:'idle','Needs all-in':'off','Not allowed':'off',Disabled:'off',Off:'off'}
export const modeOf=(state:string):Mode=>states[state]??'look'
export const agentColor=(state:string)=>tones[modeOf(state)]
/** What is going on, in a few words. */
export const headline=(agents:number,atWork:number)=>!agents?'No agents yet':atWork?formatNum(atWork)+' at work':'All at rest'
/** Jobs that start or go on once the queue gets to them. */
export const waitingJobs=(s:Snapshot)=>waits.reduce((n,state)=>n+(s.queue.counts[state]??0),0)
export function soloWriters(s:Snapshot){
  const candidates=new Set(Object.values(s.actions).filter(a=>!a.readers.length).map(a=>a.writer))
  const order=['codex','opus','fable','claude','agy','grok','glm','local']
  const score=(id:string)=>order.includes(id)?order.indexOf(id):100
  return Object.keys(s.workers).filter(id=>candidates.has(id)&&s.workers[id].probe&&s.workers[id].billing!=='api'
    &&(s.all_in||(!s.workers[id].remote&&s.workers[id].billing==='local'))&&id!=='search')
    .sort((a,b)=>score(a)-score(b)||a.localeCompare(b))
}
export function leaderRouting(s:Snapshot,chosen:string[]|null){
  const available=soloWriters(s)
  return chosen===null?available.slice(0,16):chosen.filter(id=>available.includes(id))
}
export function nextStatus(s:Snapshot){
  const q=s.queue
  return q.stopping?'Draining':q.paused?'Paused':q.hold&&q.hold.until>s.as_of?'Updating':elsewhere(s)?'Elsewhere':failing(s)?'Failing':running(s)?(countAtWork(s)?'Working':'Listening'):'Idle'
}
export const views:Record<Page,string> = { overview:'Home', live:'Live', queue:'Queue', changes:'Changes', agents:'Everything', usage:'Usage', compute:'Compute', integrations:'Connections',
  routes:'Routes', memory:'Shared memory', network:'Network', analytics:'Analytics', spend:'Spend', improve:'Improve', updates:'Updates', community:'Contribute' }
