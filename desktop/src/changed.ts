import type { Job, Snapshot } from './types'

type Queue=Snapshot['queue']
// The words of the engine for how a job stands. `src/queue.rs` holds these lists to its own, so a word that is new
// there fails a check and not a window.
/** Jobs whose receipts stay as they are. */
export const closed=['verified','failed','already_passing','unanswered','cancelled']
/** Jobs in these states came to an end and have a result. */
export const ended=['verified','failed','already_passing','unanswered','abandoned']
/** Jobs in these states go on by themselves while the queue runs. */
export const waits=['queued','blocked','paused','uncertain','interrupted']

/** The jobs that came, among those that were here. One that is not over comes each time, so one that did not is gone. */
function merge(old:Job[],news:Job[]){
  const came=new Map(news.map(j=>[j.id,j]))
  const jobs=old.map(j=>{const now=came.get(j.id);came.delete(j.id);return now??(closed.includes(j.status)&&!j.pending?j:[])}).flat()
  return [...jobs,...came.values()]
}
/** The queue after an answer that said only what changed. */
export const follow=(was:Queue,now:Queue):Queue=>({...now,...was.older&&{older:was.older},jobs:merge(was.jobs,now.jobs)})
/** How many jobs the engine has, listed or not. It counts a job that was split as one and says how many pieces there are. */
const total=(queue:Queue)=>Object.values(queue.all_counts).reduce<number>((n,m)=>n+(m??0),queue.pieces??0)

/** Chooses what to ask the engine for, and when. Mostly it is what changed since the last answer. Where jobs are missing it
 * is all there is. If some are missing again and again right after that, the page and the engine do not count alike. Then
 * all come each time, so that no job goes and comes, and with many of them the looks are further apart. */
export function chooser(){
  // Whether the last answer had all jobs, how many of those came since one with only what changed left none out, and
  // how many jobs the engine has.
  let whole=false,again=0,jobs=0
  return {
    /** From when on the next answer says what changed. With 0 it says all there is. */
    since(had:Snapshot|null){
      if(!had){again=0;return 0}
      const fits=total(had.queue)===had.queue.jobs.length+(had.queue.older??0)
      if(fits&&!whole)again=0
      // A minute more, for a receipt that was just being written.
      return fits&&again<3?Math.max(0,had.as_of-60):0
    },
    /** An answer came to this question. */
    came(since:number,queue:Queue){
      whole=!since;jobs=total(queue)
      if(whole)again++
    },
    /** How long to wait for the next look, in milliseconds. For what changed the engine reads as little with very many jobs
     * as with few. A look at each of them takes it longer the more there are, so those are further apart. */
    wait:(busy:boolean)=>Math.min(30_000,Math.max(busy?1300:3500,again<3?0:jobs/4)),
  }
}
