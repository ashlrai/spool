// What waits for a person, for the tests of the app and of the phone.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { nativeBridge } from './native'
import type { Entry, Inbox } from '../src/types'

type Native=ReturnType<typeof nativeBridge>
export const now=Math.floor(Date.now()/1000),minute=60,hour=3600
export const kinds:Inbox['always']=[['held','Try a job that broke off again, up to three times.'],['stale','Add jobs again when the pool changed after they were.'],['question','Tell agents to decide their questions themselves.'],['failed','Let failed jobs go.'],
  ['review','Let changes go that came back as you asked.'],['closed','Let closed pull requests go.'],['script','Keep the scripts that you changed.'],
  ['page','Read Duet’s credit on Claude’s usage page, once an hour, behind your other windows.']].map(([kind,says])=>({kind,says,on:false}))
const nameOf=(job:string)=>'“'+job[0].toUpperCase()+job.slice(1).replaceAll('-',' ')+'”'
const broke=(work:string)=>'The check of '+work+' broke. Try again?',unknown='The check itself did not run through, so nobody knows whether the change is good.'
const waits='If you do nothing, the work waits.',given='Nobody does this work, and nothing of it is used.'
const held=(job:string,ago:number):Entry=>({id:'held-'+job,kind:'held',job,ask:broke(nameOf(job)),why:unknown,waiting:1,since:now-ago,nothing:waits,best:'It comes first because the change may be good already.',
  answers:[{id:'retry',label:'Try again',then:'The next agent with room goes on with it.',away:true},{id:'cancel',label:'Cancel it',then:given,away:true}],
  all:{ask:broke('3 jobs'),why:unknown,answers:[{label:'Try again',then:'The next agent with room goes on with them.'},{label:'Cancel them',then:given}]}})
/** One of nearly each kind, in the order of the engine. */
export const several:Entry[]=[
  {id:'signin-codex-local',kind:'signin',ask:'Sign in to Codex on this computer.',why:'Nobody is signed in there, so its agents cannot work.',provider:'codex',host:'local',waiting:4,since:now-2*hour,nothing:'If you do nothing, its agents rest and others do the work.',
    answers:[{id:'signin',label:'Sign in',then:'Its agents work again after it.',doing:'Sign in in the window that opened. Spool goes on when you are done.',done:'Codex works again on this computer.',away:false},{id:'done',label:'I signed in',then:'Spool looks whether it worked.',doing:'Checking…',done:'Codex works again on this computer.',away:true},{id:'off',label:'Do without it',then:'Its agents get no work until you turn them on again.',away:true}]},
  held('parser-errors',5*hour),held('date-format',3*hour),held('retry-logic',hour),
  {id:'question-1',kind:'question',from:'claude',job:'export-csv',ask:'Should the export keep the old column names? I would keep them and add the new ones beside them.',why:'Its job waits for your answer.',waiting:1,since:now-12*minute,nothing:'If you do nothing, this job waits. All others go on.',
    answers:[{id:'1',label:'Keep both',then:'It goes on with this.',away:true},{id:'2',label:'Only the new ones',then:'It goes on with this.',away:true},{id:'yourself',label:'You decide',then:'It decides within what it may already do, and says how.',away:true}],text:{label:'Say something else',then:'It goes on with your words.'}},
  {id:'failed-dark-colors',kind:'failed',job:'dark-colors',ask:'No agent could finish “Dark colors”. Try again?',why:'Every try failed its check or used up its budget. Only you know whether you still want it.',waiting:0,since:now-6*hour,
    answers:[{id:'again',label:'Try it again',then:'An agent starts over as soon as one has room. The last tries took 41.2K tokens.',away:true},{id:'go',label:'Drop it',then:'Nothing is lost, since no change was made. You find it under Work, Failed.',away:true},
      {id:'open',label:'See what happened',then:'Each try, and what its check said.',open:'job',away:false}],text:{label:'Say what should change',then:'An agent starts over with your words.'},
    best:'It comes first because the work is still missing.',nothing:'If you do nothing, this question goes away after a week and the work stays undone.'},
  {id:'closed-main-41',kind:'closed',ask:'Leave pull request 41 closed?',why:'Somebody closed it without a merge, and only they know why.',waiting:0,since:now-8*hour,nothing:'If you do nothing, it stays closed.',best:'It comes first because somebody closed it on purpose.',
    answers:[{id:'go',label:'Leave it closed',then:'What is in it goes out again with the next change that lands.',away:true},{id:'open',label:'Open it',then:'You can open it again on GitHub.',open:'https://example.test/pull/41',away:true}]},
  {id:'policy-1',kind:'policy',ask:'Approve the maintenance again?',why:'You approved it for an earlier version of the pool: look for new models, every 24 hours.',waiting:0,nothing:'If you do nothing, it stays off.',
    answers:[{id:'approve',label:'Approve it again',then:'Spool keeps these programs up to date again.',away:false},{id:'open',label:'Look at it',then:'What it does, and how often.',open:'updates',away:false},{id:'go',label:'Leave it off',then:'Spool updates nothing by itself.',away:true}]},
]
/** Asks as an agent does. The same command brings the answer later. */
export const ask=(native:Native,text:string,...choices:string[]):string|null=>native.cli('ask',text,...choices.flatMap(c=>['--choice',c])).answer
/** Lets everything asked so far have waited a minute longer, so that the order is sure. */
export function older(native:Native){
  const file=join(native.root,'.spool','inbox.json'),book=JSON.parse(readFileSync(file,'utf8')) as {questions:Record<string,{at:number}>}
  for(const q of Object.values(book.questions))q.at-=minute
  writeFileSync(file,JSON.stringify(book))
}
/** A mission whose check never passes, in `never.json`. After one attempt its job has failed. */
export function hopeless(root:string){
  const mission=JSON.parse(readFileSync(join(root,'mission.json'),'utf8'))
  writeFileSync(join(root,'never.json'),JSON.stringify({...mission,verify:[mission.verify[0],'-c','raise SystemExit(1)'],guards:[],budget:1,attempts:1}))
}
