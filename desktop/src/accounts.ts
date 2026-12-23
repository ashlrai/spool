import { arrange, owners, type Layout, type LayoutState } from './layout'
import { about, until } from './model'
import type { Account, Limit } from './types'
import type { App } from './useSpool'

// The engine names the accounts and their limits. This is how the app puts
// their numbers and states into a few words, the same wherever it shows one.

/** What nobody ever read stands last, whatever the groups are. */
export const later='Not read yet'
const many:Record<string,string>={Subscription:'Subscriptions','Persistent agent':'Persistent agents','API key':'API keys','Local model':'Local models',Computer:'Computers'}
/** The accounts in the order and the groups this person chose. A new one stands where the engine lists it. */
export function grouped(accounts:Account[],{order,by}:Pick<Layout['pool'],'order'|'by'>){
  const all=new Map(accounts.map(a=>[a.id,a])),groups=new Map<string,Account[]>()
  for(const id of arrange({order},[...all.keys()]).order){
    const a=all.get(id)!,own=a.kind==='Local model'||a.kind==='Computer'
    const name=a.never_read?later:by==='kind'?many[a.kind]??a.kind:by==='maker'?a.maker??(own?owners.computers:owners.other):'All accounts'
    groups.set(name,[...groups.get(name)??[],a])
  }
  return [...groups].map(([name,accounts])=>({name,accounts})).sort((a,b)=>Number(a.name===later)-Number(b.name===later))
}
/** What helps an account that has no number yet, and doing it. */
const fixes:Record<NonNullable<Account['fix']>,[string,(app:App,a:Account)=>void]>={
  key:['Connect',(app,account)=>app.requireTrust()&&app.open({type:'connect',account})],
  sign_in:['Sign in',(app,a)=>app.open({type:'agent',id:a.workers[0]})],
  turn_on:['See how to turn it on',app=>app.navigate('agents')],
  refresh:['Read it now',app=>void app.pull(true)],
  offers:['Check offers',app=>app.navigate('usage','Offers')],
  credit:['Enter what is left',(app,account)=>app.requireTrust()&&app.open({type:'credit',account})],
  page:['Connect its usage page',app=>app.navigate('usage','Grok')],
  program:['See what it needs',app=>app.navigate('usage')],
}
export const helpFor=(a:Account)=>a.fix&&fixes[a.fix]

/** The pool as this person arranged it, and how to arrange it. */
export function arranged(app:App,{layout:{pool},change}:LayoutState){
  const groups=grouped(app.snapshot?.accounts??[],pool),rows=groups.flatMap(g=>g.accounts)
  return {groups,rows,ids:rows.map(a=>a.id),groupOf:(id:string)=>groups.find(g=>g.accounts.some(a=>a.id===id)),
    // Another pool can have other accounts. What is not in this one keeps its place behind.
    set:({order=[],...patch}:Partial<Layout['pool']>)=>change({pool:{...pool,...patch,order:[...order,...pool.order]}})}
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
export const share=(l:Limit,used:boolean)=>l.dollars_left!=null&&l.dollars!=null?dollars(used?l.dollars-l.dollars_left:l.dollars_left):
  l.percent_left==null?'':about(used?100-l.percent_left:l.percent_left)
/** Cents say nothing about hundreds of dollars. */
const dollars=(n:number)=>'$'+n.toFixed(n>=100||!n?0:2)
/** What stands in place of a number that nobody has, or that says nothing any more. */
export const instead=(l:Limit,now:number)=>l.resets_at&&l.state==='used_up'?'back in '+roughly(l.resets_at-now):
  l.resets_at&&l.state==='blocked'?'blocked for '+roughly(l.resets_at-now):next(l,'short')||(words[l.state]??'')

const states:Record<string,string>={signed_out:'signed out',too_new:'too new for this Spool',unread:'not read yet',unchecked:'not checked yet',needs_key:'not connected',no_limit:'no limit for conversations'}
/** What stands in place of a number: nothing where the limits say it all. */
export function stateOf(a:Account,now:number){
  if(a.state==='paused')return 'paused'+(a.paused_until?', '+until(a.paused_until,now):'')
  return a.limits.length&&!['signed_out','too_new'].includes(a.state)?'':states[a.state]??a.state.replace(/_/g,' ')
}
/** What else has to be said of an account, the most urgent first, and whether it is a warning.
    One line has little room for it, but shows itself when a credit ends. */
export function news(a:Account,now:number,brief=false):[string,boolean]{
  const state=stateOf(a,now),first=(of:(l:Limit)=>number|false|null|undefined)=>a.limits.map(of).filter((t):t is number=>!!t).sort((x,y)=>x-y)[0]
  if(state)return [state,['signed_out','too_new'].includes(a.state)]
  const out=first(l=>l.runs_out_at),read=first(l=>l.state==='old'&&l.read_at),end=first(l=>l.state==='current'&&l.ends_at)
  if(out)return [(brief?'':'runs ')+'out in '+roughly(out-now),true]
  return [read?brief?roughly(now-read)+' old':'read '+roughly(now-read)+' ago':end&&!brief?'ends in '+roughly(end-now):'',false]
}
export const tightest=(a:Account)=>a.limits.find(l=>l.tightest)
/** Whether nothing can be had from it now. */
export const resting=(a:Account)=>['used_up','blocked','paused','ended','signed_out','too_new','offline'].includes(a.state)
/** "54% left", or the word for why there is no number. */
export const said=(l:Limit,used:boolean)=>inWords(l)??(l.estimated?'about ':'')+share(l,used)+(used?' used':' left')
/** "used up, back in 3h", where anything says when. */
export const usedUp=(until:number|null|undefined,now:number)=>'used up'+(until&&until>now?', back in '+roughly(until-now):'')
/** What is left of an account and for how long: "54% left, resets in 3d". */
export function standing(a:Account,now:number,used:boolean){
  const [word]=news(a,now,true),l=tightest(a)
  if(stateOf(a,now)||!l)return word
  if(l.state==='used_up')return l.next_at?said(l,used):usedUp(l.resets_at,now)
  if(l.state==='blocked')return instead(l,now)
  const end=l.state==='current'?l.resets_at??l.ends_at:null
  return said(l,used)+(word?', '+word:end?(l.resets_at?', resets in ':', ends in ')+roughly(end-now):'')
}
/** An account in one line, for who cannot see the row. */
export function spoken(a:Account,now:number,used:boolean){
  const [word]=news(a,now,true),l=tightest(a)
  if(stateOf(a,now)||!l)return a.name+(word&&', '+word)
  const end=l.state==='ended'||l.state==='started_over'?null:l.resets_at??l.ends_at
  return a.name+', '+l.name+' '+said(l,used)+(end?', '+(l.resets_at?'resets in ':'ends in ')+until(end,now):'')+(word&&', '+word)
}
