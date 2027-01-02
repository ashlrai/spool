// What the window asks the engine for, look by look. No page is open here: a made-up engine answers as
// `queue::activity` does, and what the real one says is in tests/scale.rs.
import {expect,test} from './app'
import {chooser,closed,ended,follow} from '../src/changed'
import {calm} from './demo'
import {jobSays,pretty} from '../src/model'
import type {Job,Snapshot} from '../src/types'

const day=86400,start=1_790_000_000
type Row={id:string;status:string;updated_at:number;piece?:Job['piece']}
/** All that the engine has. It sends what is open or was given up each time, and what is over if it changed since. */
function factory(rows:Row[],counts=true){
  let now=start,had:Snapshot|null=null
  const asks=chooser(),asked:number[]=[]
  return {
    asked,
    wait:asks.wait,
    get all(){return asked.filter(since=>!since).length},
    get shown(){return had!.queue.jobs.map(j=>j.id)},
    add(...more:Row[]){rows.push(...more)},
    /** The window looks once, so many seconds after the last time. */
    look(after=4){
      now+=after
      const since=asks.since(had)
      const all_counts:Record<string,number>={}
      const over=['verified','failed','already_passing','unanswered','cancelled','no word that the window knows']
      const pieces=rows.filter(j=>j.piece&&over.includes(j.status))
      for(const row of rows)if(!pieces.includes(row))all_counts[row.status]=(all_counts[row.status]??0)+1
      const jobs=rows.filter(j=>!over.includes(j.status)||j.updated_at>=since)
        .map(j=>({...calm.snapshot.queue.jobs[0],...j,calling:undefined,pending:false}) as Job)
      const said={...calm.snapshot.queue,older:undefined,all_counts,jobs,...counts&&{pieces:pieces.length}}
      had={...calm.snapshot,as_of:now,queue:since&&had?follow(had.queue,said):said}
      asks.came(since,said)
      asked.push(since)
    },
  }
}
const old=(id:string,status:string):Row=>({id,status,updated_at:start-day})

test('a job that is over in any way stays in the list, and the window asks only for what changed',()=>{
  const over=[...new Set([...closed,...ended,'unanswered'])]
  const engine=factory([old('waits','queued'),...over.map(status=>old(status,status))])
  for(let n=0;n<20;n++){
    engine.look()
    expect(engine.shown.sort(),'look '+(n+1)).toEqual(['waits',...over].sort())
  }
  expect(engine.asked.map(Boolean)).toEqual([false,...Array(19).fill(true)])
})

test('a job that was split is counted once, and its pieces bring no look at all jobs',()=>{
  const pieces=['wide-s1','wide-s2','wide-join'].map(id=>({...old(id,'verified'),piece:{of:'wide'}}))
  const engine=factory([old('wide','verified'),...pieces])
  for(let n=0;n<8;n++){
    engine.look()
    expect(engine.shown.sort(),'look '+(n+1)).toEqual(['wide','wide-join','wide-s1','wide-s2'])
  }
  expect(engine.all).toBe(1)
  // An older engine does not say how many pieces there are. Then all come each time, and none is missing.
  const older=factory([old('wide','verified'),...pieces],false)
  for(let n=0;n<8;n++)older.look()
  expect(older.shown.sort()).toEqual(['wide','wide-join','wide-s1','wide-s2'])
})

test('where jobs are missing again and again, all come each time, none goes and comes, and many make the looks rarer',()=>{
  const odd=Array.from({length:20_000},(_,n)=>old('odd-'+n,'no word that the window knows'))
  const engine=factory([old('waits','queued'),...odd])
  const missing=[],waits=[]
  for(let n=1;n<=12;n++){
    engine.look()
    if(!engine.shown.includes('odd-7'))missing.push(n)
    waits.push(Math.round(engine.wait(false)))
  }
  // It was every second look, for as long as the window was open.
  expect(missing).toEqual([2,4])
  // A look at all of these takes the engine nearly a second.
  expect(waits).toEqual([...Array(4).fill(3500),...Array(8).fill(5000)])
})

test('a job that went missing once comes at once, however short the last look at all was ago',()=>{
  const engine=factory([old('waits','queued')])
  for(let n=0;n<3;n++){
    engine.look();engine.look()
    // It ended long ago, and no answer has brought it.
    engine.add(old('forgotten-'+n,'verified'))
    engine.look()
    expect(engine.shown).not.toContain('forgotten-'+n)
    engine.look()
    expect(engine.shown).toContain('forgotten-'+n)
  }
  expect(engine.all).toBe(4)
})

test('the next look comes as soon with forty thousand jobs as with one, because it reads only what changed',()=>{
  for(const many of [1,40_000]){
    const engine=factory(Array.from({length:many},(_,n)=>old('job-'+n,'verified')))
    for(let n=0;n<4;n++){
      engine.look()
      expect([engine.wait(true),engine.wait(false)],many+' jobs, look '+(n+1)).toEqual([1300,3500])
    }
    expect(engine.all).toBe(1)
  }
})

test('each way in which a job can end has words for what it means',()=>{
  const s={...calm.snapshot,queue:{...calm.snapshot.queue,paused:false}}
  for(const status of ended.filter(status=>status!=='verified')){
    const job={...s.queue.jobs[0],pool_sha256:s.pool_sha256,status,reason:null,calling:undefined,pending:false} as Job
    expect(jobSays(s,job),pretty(status)).not.toBe('')
  }
})
