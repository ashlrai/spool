import { useCallback, useEffect, useRef, useState } from 'react'
import type { Operation } from './types'
import type { App } from './useSpool'

export type Report={pool_sha256:string}

// One read per view. Ignore replies after a factory change or unmount. A
// timer never issues a live request or replaces an active check, and gives
// way to a check that a person asks for.
export function useReport<T extends Report>(app:App,op:Operation|null,interval=0){
  const [data,setData]=useState<T|null>(null)
  const [busy,setBusy]=useState(false)
  const [error,setError]=useState('')
  const generation=useRef(0)
  const active=useRef<'timer'|'person'|null>(null)
  const {call}=app
  const token=app.session?.token
  const hash=app.snapshot?.pool_sha256
  const trusted=app.session?.access.trusted
  const key=JSON.stringify(op)
  const load=useCallback(async(request:Operation,manual=true)=>{
    if(!trusted||active.current==='person'||(active.current&&!manual))return
    const ticket=++generation.current
    active.current=manual?'person':'timer'
    if(manual)setBusy(true)
    try{
      const row=await call<T>(request)
      if(ticket!==generation.current)return
      if(!hash || row?.pool_sha256!==hash)throw Error('Factory changed. Reopen its pool before continuing.')
      setData(row);setError('')
    }catch(err){
      if(ticket===generation.current)setError(err instanceof Error?err.message:String(err))
    }finally{
      if(ticket===generation.current){active.current=null;setBusy(false)}
    }
  },[trusted,call,hash])
  useEffect(()=>{
    generation.current++
    active.current=null
    setData(null);setError('');setBusy(false)
    const request=JSON.parse(key) as Operation|null
    if(!request||!trusted)return
    void load(request)
    const id=interval?setInterval(()=>{if(!document.hidden)void load(request,false)},interval):0
    return ()=>{generation.current++;clearInterval(id)}
  },[token,key,trusted,load,interval])
  return {data:data?.pool_sha256===hash?data:null,error,busy,load}
}

/** The last report of this pool, so that a page stays in place while the next one loads. */
export function useKept<T extends Report>(data:T|null,hash:string){
  const [kept,setKept]=useState(data)
  if(data&&data!==kept)setKept(data)
  return data??(kept?.pool_sha256===hash?kept:null)
}
