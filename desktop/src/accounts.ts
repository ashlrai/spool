import { arrange, owners, type Layout, type LayoutState } from './layout'
import { about, lastUsed, meterName, percent, readingValid, until } from './model'
import { talks } from './talkWords'
import type { Account, Limit, Reading, Snapshot } from './types'
import type { App } from './useSpool'

// The engine names the accounts and their limits. This is how the app puts
// their numbers and states into a few words, the same wherever it shows one.

/** The groups say what an account is, in this order, and never whether it could be read. */
const many:Record<string,string>={Subscription:'Subscriptions','Persistent agent':'Persistent agents',Organization:'Organizations','API credit':'API credits','API key':'API keys','Local model':'Local models',Computer:'Computers'}
const rank=Object.values(many)
/** When something of it ends next, by its limits or because it runs out. */
const soonest=(a:Account,now:number)=>Math.min(...a.limits.flatMap(l=>[l.runs_out_at,l.resets_at,l.ends_at]).filter((at):at is number=>!!at&&at>now))
/** The accounts in the order and the groups this person chose. A new one stands where the engine lists it. */
export function grouped(accounts:Account[],{order,by,soon}:Pick<Layout['pool'],'order'|'by'|'soon'>,now:number){
  const all=new Map(accounts.map(a=>[a.id,a])),groups=new Map<string,Account[]>()
  for(const id of arrange({order},[...all.keys()]).order){
    const a=all.get(id)!,own=a.kind==='Local model'||a.kind==='Computer'
    const name=by==='kind'?many[a.kind]??a.kind:by==='maker'?a.maker??(own?owners.computers:owners.other):'All accounts'
    groups.set(name,[...groups.get(name)??[],a])
  }
  const list=[...groups].map(([name,accounts])=>({name,accounts:soon?accounts.sort((x,y)=>soonest(x,now)-soonest(y,now)||0):accounts}))
  return by==='kind'?list.sort((x,y)=>rank.indexOf(x.name)-rank.indexOf(y.name)):list
}
export function hasConsole(app:App,a:Account){
  return a.mark==='anthropic'&&a.kind==='Organization'&&!navigator.platform.startsWith('Win')&&a.workers.some(id=>{
    const w=app.snapshot?.workers[id]
    return w?.provider==='claude-console'&&(!w.peer||w.peer==='local')
  })
}

/** The credit that a person reads for Spool on a billing page. A limit that the pool file sets is none, and an account that pays by use has none. */
export const creditOf=(a:Account)=>a.limits.find(l=>/-(credit|grant)$/.test(l.id))

/** What helps an account, in a word or two for its row and in full, and doing it. */
const fixes:Record<NonNullable<Account['fix']>,[string,string,(app:App,a:Account)=>void]>={
  key:['Connect','Connect it',(app,account)=>app.requireTrust()&&app.open({type:'connect',account})],
  credit:['Connect','Enter what is left',(app,account)=>app.requireTrust()&&app.open({type:hasConsole(app,account)&&!creditOf(account)?.dollars?'connect':'credit',account})],
  sign_in:['Sign in','Sign in',(app,a)=>hasConsole(app,a)?app.requireTrust()&&app.open({type:'connect',account:a}):app.open({type:'agent',id:a.workers[0]})],
  turn_on:['Turn on','See how to turn it on',app=>app.navigate('agents')],
  refresh:['Read now','Read it now',app=>void app.pull(true)],
  offers:['Connect','Connect its usage page',app=>app.navigate('usage','Offers')],
  page:['Connect','Connect its usage page',app=>app.navigate('usage','Grok')],
  program:['Connect','See what it needs',app=>app.navigate('usage')],
  agent:['Connect','Copy the link to what it needs',app=>app.copy('https://spoolsf.com/docs/persistent-agents')],
}
export const helpFor=(a:Account)=>talks(a)?undefined:a.fix&&fixes[a.fix]
/** The same for its row. A credit that somebody entered says more than the key that a job would need. */
export const lacks=(a:Account)=>tightest(a)?.dollars_left==null?helpFor(a):undefined

export type LocalModel={id:string;name:string;words:string;disk?:number;memory?:number}
/** The models that a computer of one's own would use: those of its workers that are on, each once. */
export function modelsOf(s:Snapshot,a:Account):LocalModel[]{
  const found=new Map<string,LocalModel>()
  if(a.kind==='Local model')for(const id of a.workers){
    const {off,uses}=s.workers[id]??{},size=a.sizes?.[id]
    if(!off&&uses?.model&&!found.has(uses.model))found.set(uses.model,{id:uses.model,name:uses.name,words:uses.words,disk:size?.disk_bytes,memory:size?.memory_bytes})
  }
  return [...found.values()]
}
/** The row of this computer has the name of its model, because the two do not fit beside each other, and says "here". Its
 * group already says that it is local. With several models only the job decides, so nothing here names one. */
export const modelHere=(a:Account,models:LocalModel[])=>a.name!=='This computer'||!models.length?undefined:
  models.length===1?{name:models[0].name,word:'here'}:{name:a.name,word:models.length+' models'}

/** The pool as this person arranged it, and how to arrange it. */
export function arranged(app:App,{layout:{pool},change}:LayoutState){
  const groups=grouped(app.snapshot?.accounts??[],pool,app.now),rows=groups.flatMap(g=>g.accounts),ids=rows.map(a=>a.id)
  return {groups,rows,ids,groupOf:(id:string)=>groups.find(g=>g.accounts.some(a=>a.id===id)),
    // Another pool can have other accounts. What is not in this one keeps its place behind. Who moves
    // one wants their own order, and not the one by time.
    set:({order=ids,...patch}:Partial<Layout['pool']>)=>change({pool:{...pool,...patch,...order.join()!==ids.join()&&{order:[...order,...pool.order],soon:false}}})}
}

const words:Partial<Record<Limit['state'],string>>={used_up:'used up',blocked:'blocked',unread:'not read',started_over:'started over',ended:'ended'}
/** "next $400 in Jan". It comes at midnight in UTC, which is still another month in America. */
const next=(l:Limit,month:'short'|'long')=>l.state==='used_up'&&l.next_at?
  `next ${dollars(l.next_dollars!)} in ${new Date(l.next_at*1000).toLocaleDateString('en-US',{month,timeZone:'UTC'})}`:''
/** The word for a limit that has no number to show. */
const inWords=(l:Limit)=>words[l.state]&&[words[l.state],next(l,'long')].filter(Boolean).join(', ')
/** A time in one number of two digits. That is enough for a glance, and the tooltip has the exact one. */
export function roughly(seconds:number){
  const minutes=Math.max(1,Math.round(seconds/60)),hours=Math.round(minutes/60)
  return minutes<100?minutes+'m':hours<48?hours+'h':Math.round(hours/24)+'d'
}
/** The share of a limit that is left or used, or its dollars. */
export const share=(l:Limit,used:boolean)=>{
  if(l.dollars_left!=null){
    if(!used)return dollars(l.dollars_left)
    if(l.dollars!=null)return dollars(l.dollars-l.dollars_left)
  }
  return l.percent_left==null?'':about(used?100-l.percent_left:l.percent_left)
}
/** Exact dollar evidence from this limit. A percentage alone is never money. */
export function creditDollars(l:Limit,used:boolean):string|null{
  const {dollars_left:left,dollars:total}=l
  if(typeof left!=='number'||!Number.isFinite(left)||left<0||
    total!=null&&(typeof total!=='number'||!Number.isFinite(total)||total<=0||left>total)||
    used&&total==null)return null
  const n=used?total!-left:left
  return n>0&&n<.01?'<$0.01':'$'+n.toFixed(Number.isInteger(n)?0:2)
}
/** Cents say nothing about hundreds of dollars. */
const dollars=(n:number)=>'$'+n.toFixed(n>=100||!n?0:2)
const states:Record<string,string>={signed_out:'signed out',too_new:'too new for this Spool',unread:'not read yet',unchecked:'not checked yet',needs_key:'not connected',no_limit:'no limit for conversations'}
const moods={working:'reported work',waits:'waits for you',idle:'connected',unseen:'not seen for a week'}
/** A timestamp is evidence only if it is real and not in the future. */
export function mateSeen(a:Account,now:number){
  const at=a.teammate?.seen_at
  return typeof at==='number'&&Number.isFinite(at)&&at>0&&at<=now?at:null
}
/** Only the bounded owner-local receipt may supply current reported activity. */
export function mateActive(a:Account,now:number){
  const r=a.teammate?.activity
  return !!r&&r.source==='owner_local'&&Number.isSafeInteger(r.at)&&Number.isSafeInteger(r.until)&&r.at>0&&r.at<=now&&r.until===r.at+120&&now<r.until
}
/** How a persistent agent is, by its activity report or what it last left; not a live model call. */
export function mood(a:Account,now?:number){
  const mate=a.teammate;if(!mate)return
  if(a.fix==='refresh')return 'not looked for yet'
  if(mateActive(a,now??Math.floor(Date.now()/1000)))return 'working (owner-local activity report; provider session unverified)'
  if(mate.state==='working'){
    const at=mate.seen_at
    if(typeof at!=='number'||!Number.isFinite(at)||at<=0||mate.failed||!mate.open.length||
      (now!==undefined&&(at>now||now-at>=86400)))return 'work unconfirmed'
  }
  return moods[mate.state]
}
/** The explicit distinction from the separately measured subscription. */
export function mateWork(a:Account,now:number){
  if(mateActive(a,now))return 'Owner-local activity report (provider session unverified), expires in '+roughly(a.teammate!.activity!.until-now)+'. Live session, model and entitlement unconfirmed'
  if(a.teammate?.state!=='working')return ''
  const at=mateSeen(a,now)
  return (at===null?'Last observation unavailable':'Last seen '+roughly(now-at)+' ago')+'. Live session, model and entitlement unconfirmed'
}
/** What stands in place of a number: nothing where the limits say it all. */
export function stateOf(a:Account,now:number){
  if(a.state==='paused')return 'paused'+(a.paused_until?', '+until(a.paused_until,now):'')
  if(a.teammate&&!a.limits.length)return mood(a,now)!
  return a.limits.length&&!['signed_out','too_new'].includes(a.state)?'':states[a.state]??a.state.replace(/_/g,' ')
}
/** What else has to be said of an account, the most urgent first. */
function news(a:Account,now:number){
  const state=stateOf(a,now),first=(of:(l:Limit)=>number|false|null|undefined)=>a.limits.map(of).filter((t):t is number=>!!t).sort((x,y)=>x-y)[0]
  if(state)return state
  const out=first(l=>l.runs_out_at),read=first(l=>l.state==='old'&&l.read_at)
  return out?'out in '+roughly(out-now):read?roughly(now-read)+' old':''
}
export const tightest=(a:Account)=>a.limits.find(l=>l.tightest)
/** The limits a row draws: the one to watch, and one more that holds for the whole account. */
export function drawn(a:Account){
  const first=tightest(a)
  return first?[first,...a.limits.filter(l=>l!==first&&!l.only_for&&l.id!=='own'&&l.percent_left!=null).slice(0,1)]:[]
}
/** A provider label is not an account identity. The engine's bot 'uses' comes from the model
 * catalog, not a binding to the currently signed-in account. Distinct subscription rows count
 * as candidates even if one has not been read. API credits and organizations are separate. */
export function multiplePlans(plan:Account,accounts:Account[]|undefined){
  return plan.kind==='Subscription'&&!!accounts?.some(other=>other.id!==plan.id&&other.kind==='Subscription'&&
    (Boolean(plan.mark)&&other.mark===plan.mark||Boolean(plan.maker&&plan.tool)&&other.maker===plan.maker&&other.tool===plan.tool))
}
type MateAllowance={number?:string;says:string}
/** An allowance without a thread of its own. */
export function mateAllowance(a:Account,accounts:Account[]|undefined,used:boolean,now:number):MateAllowance|undefined{
  if(a.kind!=='Persistent agent')return
  if(!a.uses)return a.state==='no_limit'&&!a.limits.length?{number:'∞',says:states.no_limit}:undefined
  const plan=accounts?.find(o=>o.id===a.uses)
  if(!plan)return {says:'shared limit not read'}
  if(multiplePlans(plan,accounts))return {says:'multiple matching subscription accounts; agent account unconfirmed'}
  const prefix='uses the '+plan.name.replace(/ subscription$/,'')+' subscription'
  const l=tightest(plan),left=l?.percent_left,n=left==null?undefined:about(used?100-left:left)
  const last=n?', last read '+n+(used?' used':' left'):''
  // The bot's activity and its parent subscription are different facts. Never
  // turn an old or unavailable plan reading into a live capacity indicator.
  if(plan.state==='signed_out'||plan.state==='paused')return {number:plan.state==='paused'?'paused':'sign in',says:prefix+', '+stateOf(plan,now)+last}
  if(!l||l.state==='unread')return {says:prefix+', shared limit not read'}
  if(l.state==='blocked')return {number:'blocked',says:prefix+', blocked'+last}
  if(l.state==='ended'||l.state==='started_over'||(l.resets_at??l.ends_at??Infinity)<=now)return {number:'not read',says:prefix+', reading expired'+last}
  if(l.state==='old')return {number:'old',says:prefix+last+(l.read_at?', '+roughly(now-l.read_at)+' old':', age unknown')}
  return n?{number:n,says:prefix+', '+n+(used?' used':' left')}:{says:prefix+', shared limit not read'}
}
/** One current observed forecast, optionally bound to its unique account limit. */
export function observedForecast(r:Reading,now:number,l?:Limit){
  const end=r.reset_at??r.expires_at
  if(r.kind!=='observed'||!readingValid(r,now)||r.doubt||end==null||!Number.isSafeInteger(end)||end<=now||
    !Number.isSafeInteger(r.observed_at)||r.observed_at!<=0||r.observed_at!>now||
    !Number.isSafeInteger(r.valid_until)||r.valid_until!<=now||
    !Number.isSafeInteger(r.observed_remaining_bps)||r.observed_remaining_bps!<0||r.observed_remaining_bps!>10000)return null
  if(l&&(l.state!=='current'||r.observed_at!==l.read_at||(l.resets_at??l.ends_at)!==end||r.observed_remaining_bps!/100!==l.percent_left))return null
  const f=r.forecast
  if(!f||typeof f!=='object')return null
  const {sure,low_bps:low,high_bps:high,left_bps:left,bps_per_hour:rate,used_up_at:out}=f as Record<string,unknown>
  const bps=(n:unknown):n is number=>typeof n==='number'&&Number.isSafeInteger(n)&&n>=0&&n<=10000
  if(typeof sure!=='boolean'||!bps(low)||!bps(high)||!bps(left)||low>left||left>high||sure&&high-low>1000||
    typeof rate!=='number'||!Number.isSafeInteger(rate)||rate<0||
    out!=null&&(typeof out!=='number'||!Number.isSafeInteger(out)||out<=now||out>end))return null
  if(l&&(l.runs_out_at?out!==l.runs_out_at||l.lasts_until_reset===true:out!=null||l.lasts_until_reset!==true))return null
  return {sure,low,high,rate,out:typeof out==='number'?out:null}
}
export const forecastPace=(f:NonNullable<ReturnType<typeof observedForecast>>)=>'Estimated pace '+(f.rate/100).toLocaleString('en-US',{maximumFractionDigits:2})+' percentage points/hour.'
export const uncertainForecast=(f:NonNullable<ReturnType<typeof observedForecast>>,reset:boolean)=>
  'Forecast uncertain. '+forecastPace(f)+' '+(f.low===f.high?percent(f.low/100):percent(f.low/100)+'–'+percent(f.high/100))+' may remain '+(reset?'at reset.':'at expiry.')

type Glance={known?:string;word?:string;number?:string;time?:string}
/** A worker's declared windows are jointly required. The number on any one of
 * them remains its own reading; it is not the percentage of a callable route. */
export function windowContext(s:Snapshot,id:string,now:number){
  const routes=Object.values(s.workers).filter(w=>!w.off&&w.windows.includes(id))
  if(!routes.length)return
  const other=[...new Set(routes.flatMap(w=>w.windows.filter(x=>x!==id)))],left=(key:string)=>{
    const r=s.windows[key]
    if(!r||r.doubt||!readingValid(r,now)||r.kind==='observed'&&(!Number.isFinite(r.observed_at)||r.observed_at!<=0||r.observed_at!>now))return null
    const used=lastUsed(r,now)
    return used!==null&&Number.isFinite(used)&&used>=0&&used<=100?100-used:null
  }
  const own=left(id),facts=other.map(key=>({key,left:left(key),name:meterName(key)}))
  // Reservations can leave a positive reading with too few units for one worker
  // but enough for another. Entered credits are charged in dollars.
  const shortages=[{key:id,left:own,name:meterName(id)},...facts].flatMap(f=>{
    const r=s.windows[f.key]
    if(!f.left||'credit' in r||!Number.isSafeInteger(r.remaining)||r.remaining<0)return []
    const held=new Set(routes.filter(w=>w.windows.includes(f.key)&&r.remaining<w.units))
    if(!held.size)return []
    return [{held,summary:'Too few units in '+f.name+' for '+(held.size===routes.length?'any route':'some routes')}]
  })
  const empty=facts.filter(f=>f.left===0),unknown=facts.filter(f=>f.left===null),lower=facts.filter(f=>f.left!==null&&f.left>0&&own!==null&&f.left<own)
  const scope=(f:typeof facts[number])=>routes.every(w=>w.windows.includes(f.key))?'All':'Some'
  const notes=[...empty.map(f=>scope(f)+' configured routes also require exhausted '+f.name+'.'),
    ...shortages.map(f=>f.summary+'.'),
    ...unknown.map(f=>scope(f)+' configured routes also require a reading not current: '+f.name+'.'),
    ...lower.map(f=>scope(f)+' configured routes also require '+f.name+' '+percent(f.left)+' left.')]
  if(!notes.length)return
  // Keep the rack compact; the complete evidence is in its title and the account tooltip.
  const summary=empty.length?scope(empty[0])+' routes: '+empty[0].name+' used up':shortages.length?shortages[0].summary:
    unknown.length?scope(unknown[0])+' routes: '+unknown[0].name+' not current':
    (scope(lower[0])==='All'?'Also required: ':'Some routes require: ')+lower[0].name+' '+percent(lower[0].left)+' left'
  const skipForecast=routes.every(w=>shortages.some(f=>f.held.has(w))||[...empty,...unknown].some(f=>w.windows.includes(f.key)))
  return {summary,detail:notes.join(' '),uncertain:unknown.length>0,blocked:empty.length>0||shortages.length>0,skipForecast}
}

/** A model-specific window must not make the whole account look exhausted. */
export function wholeWindow(s:Snapshot,a:Account,l:Limit){
  if(l.only_for?.length)return false
  const known=a.workers.map(id=>s.workers[id]).filter(w=>w&&!w.off)
  return !known.length||l.id==='own'||known.every(w=>w.windows.includes(l.id))
}

/** One limit at a glance: what is left and when it starts over, or a word in place of both. */
export function reading(l:Limit,now:number,used:boolean):Glance{
  // An empty credit says what comes next, not when nothing ends.
  if(l.state==='used_up'&&!l.resets_at)return {word:next(l,'short').replace('next ','')||words.used_up}
  const end=l.resets_at??l.ends_at
  if(l.state==='started_over'&&end)return {word:end<=now&&now-end<60?'just reset':'reset '+roughly(now-end)+' ago'}
  if(l.state==='blocked')return {word:'blocked'+(l.resets_at?' '+roughly(l.resets_at-now):'')}
  if(l.percent_left==null)return {word:words[l.state]}
  // A number that is some minutes old is still good for a glance.
  const age=l.state==='old'&&l.read_at?now-l.read_at:0
  if(age>3600)return {word:share(l,used)+', '+(age<2*86400?Math.round(age/3600)+'h':roughly(age))+' old'}
  return {number:share(l,used),time:end?roughly(end-now):undefined}
}
/** The end of a row. `known` is what there is to say of an account that needs a hand first. */
export function glance(a:Account,now:number,used:boolean,busy:number,allowance?:MateAllowance):Glance{
  const l=tightest(a),works=busy?busy+' busy':'',help=lacks(a)
  if(a.teammate||allowance?.number&&!l){
    const report=mood(a,now)
    const word=help?.[0]??(mateActive(a,now)?'Working':a.teammate?.state==='unseen'?'Not seen':report==='reported work'?'Reported':report==='work unconfirmed'?'Unconfirmed':report?.replace(/^./,c=>c.toUpperCase()))
    const number=l?share(l,used)||reading(l,now,used).word:allowance?.number
    return number?{known:word,number}:{word}
  }
  if(help)return {known:works||(l?share(l,used):''),word:help[0]}
  if(a.state==='too_new')return {word:'too new'}
  if(a.state==='paused')return {word:'paused'+(a.paused_until?' '+roughly(a.paused_until-now):'')}
  // Its name says it all until somebody checks or uses it.
  return l?reading(l,now,used):{word:works||(['unchecked','no_limit','no_reading'].includes(a.state)?'':stateOf(a,now))}
}
/** The one fact of accounts that are out of sight: who waits for the person, else what runs out first,
    else what has the least left, and with nothing left, what is back first. A limit of one model
    says nothing about the account. */
export function gist(rows:Account[],now:number,used:boolean):{a:Account;says:string;warn?:boolean}|undefined{
  const waits=rows.find(a=>a.state==='signed_out'||a.teammate?.state==='waits')
  if(waits)return {a:waits,says:waits.teammate?'asks you':'sign in',warn:true}
  const first=(of:(l:Limit,a:Account)=>number|false|null|undefined)=>rows.flatMap(a=>a.limits.flatMap(l=>{
    const n=!l.only_for&&of(l,a)
    return typeof n==='number'?[{a,l,n}]:[]
  })).sort((x,y)=>x.n-y.n)[0]
  const out=first((l,a)=>!resting(a)&&l.runs_out_at)
  if(out)return {a:out.a,says:'out in '+roughly(out.n-now),warn:true}
  const least=first((l,a)=>!resting(a)&&l.percent_left)
  if(least)return {a:least.a,says:said(least.l,used,true)}
  const back=first(l=>l.state==='used_up'&&l.resets_at)
  return back&&{a:back.a,says:'back in '+roughly(back.n-now)}
}
/** Whether nothing can be had from it now. */
export const resting=(a:Account)=>a.teammate?a.teammate.state==='unseen':['used_up','blocked','paused','ended','signed_out','too_new','offline'].includes(a.state)
/** Presence changes appearance, never resource eligibility. */
export const appearanceResting=(a:Account,now:number)=>resting(a)&&!mateActive(a,now)
/** "54% left", or the word for why there is no number. */
export const said=(l:Limit,used:boolean,compact=false)=>{
  const word=inWords(l)
  if(word)return word
  const amount=creditDollars(l,used)
  const p=l.percent_left,pct=typeof p==='number'&&Number.isFinite(p)&&p>=0&&p<=100?about(used?100-p:p):null
  const number=amount&&pct&&!compact?amount+' ('+pct+')':compact&&amount?share(l,used):amount??pct
  return number?(l.estimated?'about ':'')+number+(used?' used':' left'):'not read'
}
/** "used up, back in 3h", where anything says when. */
export const usedUp=(until:number|null|undefined,now:number)=>'used up'+(until&&until>now?', back in '+roughly(until-now):'')
/** What is left of an account and for how long: "54% left, resets in 3d". */
export function standing(a:Account,now:number,used:boolean){
  const word=news(a,now),l=tightest(a)
  if(stateOf(a,now)||!l)return word
  if(l.state==='used_up')return l.next_at?said(l,used):usedUp(l.resets_at,now)
  if(l.state==='blocked')return 'blocked'+(l.resets_at?' for '+roughly(l.resets_at-now):'')
  const end=l.state==='current'?l.resets_at??l.ends_at:null
  return said(l,used,true)+(word?', '+word:end?(l.resets_at?', resets in ':', ends in ')+roughly(end-now):'')
}
/** An account in one line, for who cannot see the row. */
export function spoken(a:Account,now:number,used:boolean,allowance?:MateAllowance){
  if(allowance&&!a.limits.length)return [a.name,mood(a,now),allowance.says,mateWork(a,now)].filter(Boolean).join(', ')
  const word=news(a,now),l=tightest(a)
  if(stateOf(a,now)||!l)return [a.name,word,mateWork(a,now)].filter(Boolean).join(', ')
  const name=a.name+(a.teammate?', '+mood(a,now):'')
  const end=l.state==='ended'||l.state==='started_over'?null:l.resets_at??l.ends_at
  const when=l.state==='started_over'?', current limit unknown':end?', '+(l.state==='blocked'?'opens again in ':l.resets_at?'resets in ':'ends in ')+until(end,now):''
  return name+', '+l.name+' '+said(l,used)+when+(word&&', '+word)+(mateWork(a,now)?', '+mateWork(a,now):'')
}
