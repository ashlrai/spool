import { absolute, targetLabel, targetReady, workerName } from './model'
import { hostName } from './names'
import type { Snapshot } from './types'

const billingLabels:Record<string,string>={subscription:'Subscription',credit:'Credit',api:'API',local:'Local'}

/** Targets describe where a worker is intended to execute, not measured machines. */
export function ComputeTargets({snapshot,current}:{snapshot:Snapshot;current:boolean}){
  const rows=Object.entries(snapshot.workers).filter(([,w])=>!!w.target).sort(([a],[b])=>a.localeCompare(b))
  return <section className="computeTargets" aria-label="Execution targets">
    <h2>Execution targets</h2>
    <p className="caption">{current?'Declared by the pool.':'Last pool declarations; current status is unconfirmed.'} A launch host is not the execution machine. These are worker targets, not a hardware inventory or measured capacity.</p>
    {rows.length===0?<p className="caption">No explicit targets in this worker snapshot. Devices and local workers may still appear in the computer readings.</p>:<ul className="computeTargetList">
      {rows.map(([id,w])=>{
        const t=w.target!,name=workerName(id),matched=current&&!w.off&&targetReady(snapshot,w)
        return <li key={id}>
          <div><b>{name}</b>{name!==id&&<small>{id}</small>}<small>{targetLabel(t)}</small></div>
          <div><span>Launch host: {hostName(w.peer)}</span><small>Billing class: {billingLabels[w.billing]??'Unknown'}</small></div>
          <div><span className={matched?'good':'dim'}>{matched?'Recent target probe matched':current&&w.off?'Off':'Target unconfirmed'}</span>
            {w.observation&&<small title={absolute(w.observation.checked_at)}>Probe recorded {absolute(w.observation.checked_at)}</small>}
            <small>Hardware request: {t.accelerator??'Not specified'}</small>
          </div>
        </li>
      })}
    </ul>}
    <p className="caption">No CPU, memory, GPU allocation, price or remaining budget is inferred from a target or its probe. Allowances and limits belong to their own account readings. Disabled pool workers may omit target details.</p>
  </section>
}
