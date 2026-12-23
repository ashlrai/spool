import { ArrowRight, ExternalLink, RefreshCw } from 'lucide-react'
import type { ReactNode } from 'react'

/** How often a reviewed browser meter is read while Spool is open. */
export function every(seconds:number){
  const minutes=seconds/60
  return minutes===1?'every minute':'every '+minutes+' minutes'
}

export function BenefitStat({icon,label,value,note}:{icon:ReactNode;label:string;value:ReactNode;note:ReactNode}){
  return <div><span>{icon}{label}</span><strong>{value}</strong><small>{note}</small></div>
}

export function MeterChecks({blocked,busy,spin,onCheck}:{blocked:boolean;busy?:boolean;spin?:boolean;onCheck:(open:boolean)=>void}){
  return <>
    <button className="btn" disabled={blocked} onClick={()=>onCheck(false)}>
      <RefreshCw size={14} className={spin&&busy?'spin':''}/>Check now</button>
    <button className="btn" disabled={blocked} onClick={()=>onCheck(true)}>
      <ExternalLink size={14}/>Open and check</button>
  </>
}

export function SetupChanged(){
  return <p role="alert">This is not the setup you allowed. Stop the regular checks, then start them again if it is right.</p>
}

export function MonitorAsk({text,blocked,onTurnOn,onCancel}:{text:string;blocked:boolean;onTurnOn:()=>void;onCancel:()=>void}){
  return <div className="benefitTop">
    <b className="wrap">{text}</b>
    <button className="btn primary" disabled={blocked} onClick={onTurnOn}>Turn on</button>
    <button className="link" disabled={blocked} onClick={onCancel}>Cancel</button>
  </div>
}

export function NeedAccess({app,children='Spool shows this once you trust the factory.'}:{app:{open:(sheet:{type:'access'})=>void};children?:ReactNode}){
  return <div className="reviewAccess"><p>{children}</p>
    <button className="link" onClick={()=>app.open({type:'access'})}>Review access <ArrowRight size={15}/></button></div>
}
