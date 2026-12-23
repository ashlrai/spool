import { arrange, owners, type Layout, type LayoutState } from './layout'
import { about, duration, until } from './model'
import type { Account, Limit } from './types'
import type { App } from './useSpool'

// The engine names the accounts and their limits. This is how the app puts
// their numbers and states into a few words, the same wherever it shows one.

const many:Record<string,string>={Subscription:'Subscriptions','Persistent agent':'Persistent agents','API key':'API keys','Local model':'Local models',Computer:'Computers'}
/** The accounts in the order and the groups this person chose. A new one stands where the engine lists it. */
export function grouped(accounts:Account[],{order,by}:Pick<Layout['pool'],'order'|'by'>){
  const all=new Map(accounts.map(a=>[a.id,a])),groups=new Map<string,Account[]>()
  for(const id of arrange({order},[...all.keys()]).order){
    const a=all.get(id)!,own=a.kind==='Local model'||a.kind==='Computer'
    const name=by==='kind'?many[a.kind]??a.kind:by==='maker'?a.maker??(own?owners.computers:owners.other):'All accounts'
    groups.set(name,[...groups.get(name)??[],a])
  }
  return [...groups].map(([name,accounts])=>({name,accounts}))
}

/** The pool as this person arranged it, and how to arrange it. */
export function arranged(app:App,{layout:{pool},change}:LayoutState){
  const groups=grouped(app.snapshot?.accounts??[],pool),rows=groups.flatMap(g=>g.accounts)
  return {groups,rows,ids:rows.map(a=>a.id),groupOf:(id:string)=>groups.find(g=>g.accounts.some(a=>a.id===id)),
    // Another pool can have other accounts. What is not in this one keeps its place behind.
    set:({order=[],...patch}:Partial<Layout['pool']>)=>change({pool:{...pool,...patch,order:[...order,...pool.order]}})}
}

const words:Partial<Record<Limit['state'],string>>={used_up:'used up',unread:'not read',started_over:'started over',ended:'ended'}
/** The largest part of a time, for a glance. */
const roughly=(time:string)=>time.replace(/(\d+\w) \d+\w/,'$1')
/** The share of a limit that is left or used. */
export const share=(l:Limit,used:boolean)=>l.percent_left==null?'':about(used?100-l.percent_left:l.percent_left)
/** What sets a limit apart from one with a fresh number, so that no color has to say it alone. */
export const remark=(l:Limit,now:number)=>words[l.state]??(l.state==='old'?'read '+roughly(duration(now-l.read_at!))+' ago':'')
/** How long until it starts over or ends, unless that is behind us. */
export function ahead(l:Limit,now:number,brief=false){
  if(l.state==='ended'||l.state==='started_over')return ''
  const time=l.resets_at?until(l.resets_at,now):l.ends_at?'ends '+until(l.ends_at,now):''
  return brief?roughly(time):time
}

const states:Record<string,string>={signed_out:'signed out',unread:'not read',unchecked:'not checked'}
/** What stands in place of a number: nothing where the limits say it all. */
export function stateOf(a:Account,now:number){
  if(a.state==='paused')return 'paused'+(a.paused_until?', '+until(a.paused_until,now):'')
  return a.limits.length&&a.state!=='signed_out'?'':states[a.state]??a.state.replace(/_/g,' ')
}
export const tightest=(a:Account)=>a.limits.find(l=>l.tightest)
/** Whether nothing can be had from it now. */
export const resting=(a:Account)=>['used_up','paused','ended','signed_out','offline'].includes(a.state)
/** "54% left", or the word for why there is no number. */
export const said=(l:Limit,used:boolean)=>words[l.state]??share(l,used)+(used?' used':' left')
/** An account in one line, for who cannot see the row. */
export function spoken(a:Account,now:number,used:boolean){
  const state=stateOf(a,now),l=tightest(a)
  if(state||!l)return a.name+(state&&', '+state)
  const time=ahead(l,now)
  return a.name+', '+l.name+' '+said(l,used)+(time&&', '+(l.resets_at?'resets in '+time:time.replace('ends','ends in')))+(l.state==='old'?', '+remark(l,now):'')
}
