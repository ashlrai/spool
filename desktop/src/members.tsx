import { Bot, UserRound } from 'lucide-react'
import { Brand, identityMark } from './brands'
import { ownName } from './model'

/** What a person calls a team member. You and the leader are not workers. */
export function memberName(id:string){
  if(id==='operator')return 'You'
  if(id==='leader')return 'Leader'
  if(/^gb-[a-f0-9]{32}$/.test(id))return 'Grok Bot · '+id.slice(3,9)
  return ownName(id)
}

export function MemberMark({id,provider,worker,size=16,fallback=size}:{id:string;provider?:string;worker?:string;size?:number;fallback?:number}){
  const mark=identityMark(provider,worker)
  return id==='operator'?<UserRound size={15}/>:mark?<Brand id={mark} size={size}/>:<Bot size={fallback}/>
}
