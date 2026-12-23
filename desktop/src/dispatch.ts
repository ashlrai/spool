import { invoke } from '@tauri-apps/api/core'
import type { Operation } from './types'

/** How many requests wait for their answer. A shift is none of them: it goes on without the app. */
export let underway=0
export async function dispatch<T>(token:string,request:Operation){
  const counts=request.op==='work'?0:1
  underway+=counts
  try{return await invoke<T>('dispatch',{token,request})}finally{underway-=counts}
}
