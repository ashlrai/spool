import { useState } from 'react'
import { Brand } from './brands'
import { count } from './model'
import { Phrase } from './Reading'
import type { Account, AtResets, Contribution, Snapshot } from './types'
import { CheckRow, Detail, Modal } from './ui'
import type { App } from './useSpool'

const SPOOL='ashlrai/spool', GUIDE='https://github.com/ashlrai/spool/blob/main/docs/contribute.md'
const project=/^[A-Za-z0-9][A-Za-z0-9-]*\/(?!\.{1,2}$)[A-Za-z0-9_.-]+$/
const states:Record<string,string>={open:'Open',landed:'Landed',closed:'Closed'}
const named=(s:Snapshot,group:string)=>(s.accounts??[]).find(a=>a.groups.includes(group))?.name??group
/** Same rounding as `spool usage`: hundredths of a percent, to a whole percent. */
const left=(bps:number)=>Math.round(bps/100)+'%'

/** What is paid for each use never takes part, and a model of one's own loses nothing. */
const giving=(s:Snapshot|null)=>(s?.accounts??[]).filter(a=>a.may_use&&a.workers.length&&a.kind!=='API key')

/** The longest limit of a plan is the one that loses what is left. A shorter one has no `at_resets`. */
const resetsOf=(s:Snapshot,a:Account):AtResets|null|undefined=>{
  for(const l of a.limits){const r=s.windows[l.id]?.at_resets;if(r)return r}
}

/** An unread reset is left out of the average. It is never shown as zero. */
const said=(r:AtResets|null|undefined)=>{
  if(!r||r.last_bps==null&&r.average_bps==null)return 'not read yet'
  const most=(at?:boolean)=>at?'at most ':''
  const last=r.last_bps==null?'last reset not read':most(r.last_at_most)+left(r.last_bps)+' left at its last reset'
  return r.average_bps==null?last:last+', '+most(r.average_at_most)+left(r.average_bps)+' on average over four weeks'
}

/** What a plan would lose goes to the queue first, and then where its person said. */
export function Leftovers({app,s}:{app:App;s:Snapshot}){
  const all=s.leftovers,yes=all?.yes,took=Object.entries(all?.took??{}).filter(([,percent])=>percent>0),plans=giving(s)
  // Whoever has no plan has nothing to give. A yes can always be taken back.
  if(!yes&&!plans.length)return null
  return <section className="leftovers"><div className="sectionHead"><h2>Where leftovers go</h2>
      {yes?<button className="btn" disabled={app.pendingOp} onClick={()=>app.leftovers()}>Stop</button>:
        <button className="btn" onClick={()=>app.open({type:'leftovers'})}>Give them to a project</button>}</div>
    <p>{yes?'What your own jobs leave goes to '+yes.projects.join(', then ')+', at most '+yes.most+'% of each plan in a week.':
      'Your own jobs come first. What is then still left of a plan is lost when it starts over, unless you give it to an open project.'}</p>
    {plans.length>0&&<><p className="caption">What each plan had left when it started over</p>
      <ul className="leftAtReset">{plans.map(a=><li key={a.id}><Brand id={a.mark??'local'} size={20}/><b>{a.name}</b><span>{said(resetsOf(s,a))}</span></li>)}</ul></>}
    {yes&&!all.runs&&<p className="warn">Nothing keeps it going at the moment. Stop it and start it again.</p>}
    {yes&&!yes.answers&&all.latest.some(c=>c.waits?.on==='spool')&&<p className="warn">Your yes is from before Spool answered what people say to a request. Stop it and start it again to allow that.</p>}
    {all?.welcome&&<p><Phrase app={app} text={all.welcome.replace(/https:\/\/discord\S+/,url=>'[Copy the link to Discord]('+url+')')}/></p>}
    {all&&all.tried>0&&<><Detail label="Came of it">{all.landed} of {count(all.tried,'job')} landed, {all.open} still open</Detail>
      {took.length>0&&<Detail label="In the last 7 days">{took.map(([id,percent])=>percent.toFixed(1)+'% of '+named(s,id)).join(', ')}</Detail>}
      <ul className="given">{all.latest.map((c:Contribution)=><li key={c.repo+c.issue+c.at}><b>{states[c.state]??'Not sent'}</b>
        <span><Phrase app={app} text={c.url?'['+c.title.replace(/[[\]]/g,'')+']('+c.url+')':c.title}/><small>{c.repo}, {c.model==='not known'?c.agent:c.model}{c.waits&&(c.waits.on==='you'?'. It waits for you. ':'. It waits for an agent. ')+c.waits.why}</small></span></li>)}</ul></>}
  </section>
}

/** All that will happen in this person's name is said before the yes. */
export function LeftoversForm({app}:{app:App}){
  const accounts=giving(app.snapshot)
  const [text,setText]=useState(SPOOL),[most,setMost]=useState('50'),[open,setOpen]=useState('3'),[off,setOff]=useState(accounts.filter(a=>a.kind!=='Subscription').map(a=>a.id))
  const projects=text.split(/[\s,]+/).filter(Boolean),wrong=projects.find(p=>!project.test(p)),chosen=accounts.filter(a=>!off.includes(a.id))
  return <Modal app={app} title="Give leftovers to a project"><form onSubmit={e=>{e.preventDefault()
    if(projects.length&&!wrong&&chosen.length)void app.leftovers({projects,most:+most,open:+open,accounts:chosen.flatMap(a=>a.groups)})}}>
    <div className="body">
      <p>Week after week, until you stop it, Spool takes open issues that a project offers to agents. It does so only with what your plan would lose, and only while no job of your own waits.</p>
      <label className="field">Projects on GitHub, the first comes first<input required value={text} autoCapitalize="none" autoCorrect="off" spellCheck={false} onChange={e=>setText(e.target.value)} data-focus/></label>
      {wrong&&<p className="hint">{wrong} is not a project. Write it like {SPOOL}.</p>}
      <div className="inputRow"><label className="field">At most so many percent of a plan in a week<input required type="number" min={1} max={100} value={most} onChange={e=>setMost(e.target.value)}/></label>
        <label className="field">Open requests in one project<input required type="number" min={1} max={20} value={open} onChange={e=>setOpen(e.target.value)}/></label></div>
      {accounts.map(a=><CheckRow key={a.id} title={a.name} checked={!off.includes(a.id)} onChange={on=>setOff(on?off.filter(id=>id!==a.id):[...off,a.id])}/>)}
      <p>Everybody can see what it does: a comment on the issue and a pull request, both in your name on GitHub, with the model and its tokens. Where somebody who looks after the project asks for a change, it goes on: one more commit and a short comment, at most three times for each request. Nobody reads the changes before. The check of the project runs on this computer, in a sandbox. <Phrase app={app} text={'[Copy the link to all details]('+GUIDE+')'}/></p>
    </div>
    <div className="modalActions"><button type="button" className="btn" onClick={app.close}>Cancel</button><button className="btn primary" disabled={app.pendingOp||!projects.length||!!wrong||!chosen.length}>Go on every week</button></div>
  </form></Modal>
}
