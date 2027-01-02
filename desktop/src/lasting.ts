import { useCallback, useEffect, useState } from 'react'

type Stood={kept?:Record<string,unknown>;scroll?:number}
const told=window as {spoolStood?:Stood|null}
/** This app was opened again after an update, or after the try of one. */
export const restarted='spoolStood' in told
// A reload runs the same script once more, and what it tells is old by then.
const [load]=performance.getEntriesByType('navigation') as PerformanceNavigationTiming[]
const reloaded=load?.type==='reload'
/** Where the page stood before that. */
export const stood=reloaded?null:told.spoolStood

const before=new Map(Object.entries(stood?.kept??{}))
/** It was another factory that the page showed. */
export const forget=()=>before.clear()
/** What somebody has written and not sent, by the file of its factory. */
const drafts=(reloaded?written():before.get('drafts')??{}) as Record<string,Record<string,string>>
// Any menu of the right mouse button can reload the page. This window keeps it, and no file.
addEventListener('pagehide',()=>{try{sessionStorage.setItem('drafts',JSON.stringify(drafts))}catch{/* No room. */}})
function written():object{
  try{return JSON.parse(sessionStorage.getItem('drafts')??'{}')}catch{return {}}
}
/** What the page would have to find again if it ended now. */
export const lasting:Record<string,unknown>={drafts}

/** Like useState, but the value is still there after Spool restarted for an update.
 * It goes through a file, so never use it for a secret. */
export function useLasting<T>(name:string,first:T){
  const [value,set]=useState<T>(()=>before.has(name)?before.get(name) as T:first)
  // Whoever comes to this page later begins as usual.
  useEffect(()=>{before.delete(name);lasting[name]=value;return()=>{delete lasting[name]}},[name,value])
  return [value,set] as const
}

/** What somebody has written in this factory and not sent. It stays while they look at another page or factory, and through a restart. */
export const draftsOf=(file='')=>drafts[file]??={}
/** Questions with an answer that takes longer than the app waits, and where its words are kept. */
export const late=new Map<string,Record<string,string>>()
/** Such an answer is there once its question no longer waits. Only then nobody needs its words. */
export function arrived(file:string|undefined,waiting:{id:string}[]){
  const known=draftsOf(file)
  for(const [id,of] of late)if(of===known&&!waiting.some(e=>e.id===id)){delete of[id];late.delete(id)}
}
/** Each field on the page that shows such a text, to be told when it changes. */
const fields=new Set<()=>void>()
/** The text of one field, kept there. */
export function useDraft(file:string|undefined,name:string){
  const known=draftsOf(file),[text,set]=useLasting(name,known[name]??'')
  useEffect(()=>{known[name]=text},[known,name,text])
  useEffect(()=>{const read=()=>set(known[name]??'');fields.add(read);return()=>{fields.delete(read)}},[known,name,set])
  // An answer can come after this field is gone. Whether its words go or come back, the one that is there by then shows it.
  const change=useCallback((next:(was:string)=>string)=>{known[name]=next(known[name]??'');fields.forEach(read=>read())},[known,name])
  return [text,change] as const
}

/** What this person chose in a factory. An older version kept it under the content of the pool file, where any change of that file lost it. */
export function chosenIn(name:string,{file,token}:{file:string;token:string}){
  const old=localStorage.getItem(name+':'+token)
  if(old!==null){
    localStorage.removeItem(name+':'+token)
    if(localStorage.getItem(name+':'+file)===null)localStorage.setItem(name+':'+file,old)
  }
  return localStorage.getItem(name+':'+file)
}
