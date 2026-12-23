import { useContext } from 'react'
import { Bot, UserRound } from 'lucide-react'
import { Brand, identityMark } from './brands'
import { LeaderAvatar, LeaderIdentity, leaderName } from './LeaderProfile'
import { ownName } from './model'

/** What a person calls a team member. You and the leader are not workers. */
export function memberName(id:string){
  if(id==='operator')return 'You'
  if(id==='leader')return 'Leader'
  if(/^gb-[a-f0-9]{32}$/.test(id))return 'Grok Bot '+id.slice(3,9)
  return ownName(id)
}

export function useMemberName(){
  const {profile}=useContext(LeaderIdentity)
  return (id:string)=>id==='leader'?leaderName(profile):memberName(id)
}

export function MemberMark({id,provider,worker,size=16,fallback=size}:{id:string;provider?:string;worker?:string;size?:number;fallback?:number}){
  const {profile}=useContext(LeaderIdentity)
  const mark=identityMark(provider,worker)
  if(id==='leader'&&(profile.avatar||profile.image))return <LeaderAvatar profile={profile} size={size}/>
  return id==='operator'?<UserRound size={16}/>:mark?<Brand id={mark} size={size}/>:<Bot size={fallback}/>
}
