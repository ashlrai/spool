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
const held=(job:string,ago:number):Entry=>({id:'held-'+job,kind:'held',job,ask:'Try this job again?',why:'The check itself broke, so nobody knows whether its change is good.',waiting:1,since:now-ago,
  answers:[{id:'retry',label:'Try again',away:true},{id:'cancel',label:'Cancel it',away:true}]})
/** One of nearly each kind, in the order of the engine. */
export const several:Entry[]=[
  {id:'signin-codex-local',kind:'signin',ask:'Sign in to Codex on this computer.',why:'Nobody is signed in there, so its agents cannot work.',provider:'codex',host:'local',waiting:4,since:now-2*hour,
    answers:[{id:'signin',label:'Sign in',doing:'Sign in in the window that opened. Spool goes on when you are done.',done:'Codex works again on this computer.',away:false},{id:'done',label:'I signed in',doing:'Checking…',done:'Codex works again on this computer.',away:true},{id:'off',label:'Do without it',away:true}]},
  held('parser-errors',5*hour),held('date-format',3*hour),held('retry-logic',hour),
  {id:'question-1',kind:'question',from:'claude',job:'export-csv',ask:'Should the export keep the old column names? I would keep them and add the new ones beside them.',why:'Its job waits for your answer.',waiting:1,since:now-12*minute,
    answers:[{id:'1',label:'Keep both',away:true},{id:'2',label:'Only the new ones',away:true},{id:'yourself',label:'You decide',away:true}],text:{label:'Say something else'}},
  {id:'failed-dark-colors',kind:'failed',job:'dark-colors',ask:'Let this failed job go?',why:'No attempt passed the check, or its budget is used up.',waiting:0,since:now-6*hour,
    answers:[{id:'go',label:'Let it go',away:true},{id:'open',label:'See what happened',open:'job',away:false}],text:{label:'Say what should change'}},
  {id:'closed-main-41',kind:'closed',ask:'Leave this pull request closed?',why:'Somebody closed it without a merge. What is in it goes out again with the next change that lands.',waiting:0,since:now-8*hour,
    answers:[{id:'go',label:'Leave it closed',away:true},{id:'open',label:'Open it',open:'https://example.test/pull/41',away:true}]},
  {id:'policy-1',kind:'policy',ask:'Approve the maintenance again?',why:'You approved it for an earlier version of the pool: look for new models, every 24 hours.',waiting:0,
    answers:[{id:'approve',label:'Approve it again',away:false},{id:'open',label:'Look at it',open:'updates',away:false},{id:'go',label:'Leave it off',away:true}]},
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
