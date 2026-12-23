import { createContext, useContext, useEffect, useRef, useState } from 'react'
import { Compass, Moon, Sprout } from 'lucide-react'
import { Mark } from './ui'
import './leader-profile.css'

const key='spool.leader-profile'
const themes={compass:{label:'Compass',icon:Compass},moon:{label:'Moon',icon:Moon},sprout:{label:'Sprout',icon:Sprout}} as const
type Theme=keyof typeof themes
export type Profile={name:string;avatar:Theme|null;image:string|null}
const defaults:Profile={name:'',avatar:null,image:null}
const imageUrl=/^data:image\/png;base64,[A-Za-z0-9+/]+=*$/

function read():Profile{
  try{
    const value=JSON.parse(localStorage.getItem(key)??'null')
    if(value&&typeof value==='object')return {
      name:typeof value.name==='string'?value.name.slice(0,40):'',
      avatar:Object.hasOwn(themes,value.avatar)?value.avatar:null,
      image:typeof value.image==='string'&&value.image.length<=60000&&imageUrl.test(value.image)?value.image:null,
    }
  }catch{/* The default does not need storage. */}
  return defaults
}

export const LeaderIdentity=createContext<{profile:Profile;save:(patch:Partial<Profile>)=>void}>({profile:defaults,save:()=>{}})
export const leaderName=({name}:Profile)=>name.trim()||'Leader'

export function useLeaderIdentity(){
  const [profile,set]=useState(read)
  useEffect(()=>{
    const refresh=(e:StorageEvent)=>{if(e.key===key||e.key===null)set(read())}
    window.addEventListener('storage',refresh)
    return()=>window.removeEventListener('storage',refresh)
  },[])
  const save=(patch:Partial<Profile>)=>{
    const next={...profile,...patch}
    try{localStorage.setItem(key,JSON.stringify(next))}catch{/* Keep the choice in this window when storage is unavailable. */}
    set(next)
  }
  return {profile,save}
}

export function LeaderAvatar({size=20,profile}:{size?:number;profile:Profile}){
  const Icon=profile.avatar&&themes[profile.avatar].icon
  if(!profile.image&&!Icon)return <Mark size={size}/>
  return <span className="leaderAvatar" data-avatar={profile.image?'image':profile.avatar} style={{width:size,height:size}} aria-hidden="true">
    {profile.image?<img src={profile.image} alt="" width={size} height={size}/>:Icon&&<Icon size={Math.round(size*.72)}/>}
  </span>
}

async function portrait(file:File){
  if(!/^image\/(png|jpeg|webp|gif)$/.test(file.type)||file.size>8*1024*1024)throw Error('Choose a PNG, JPEG, WebP or GIF under 8 MB.')
  const url=await new Promise<string>((resolve,reject)=>{
    const reader=new FileReader()
    reader.onload=()=>resolve(String(reader.result))
    reader.onerror=reject
    reader.readAsDataURL(file)
  })
  const photo=await new Promise<HTMLImageElement>((resolve,reject)=>{
    const image=new Image()
    image.onload=()=>resolve(image)
    image.onerror=reject
    image.src=url
  })
  const canvas=document.createElement('canvas'),size=96,side=Math.min(photo.naturalWidth,photo.naturalHeight)
  canvas.width=canvas.height=size
  canvas.getContext('2d')!.drawImage(photo,(photo.naturalWidth-side)/2,(photo.naturalHeight-side)/2,side,side,0,0,size,size)
  return canvas.toDataURL('image/png')
}

export function LeaderProfile(){
  const {profile,save}=useContext(LeaderIdentity)
  const [error,setError]=useState(''),[loading,setLoading]=useState(false)
  const picker=useRef<HTMLInputElement>(null)
  async function upload(file:File){
    setError('')
    setLoading(true)
    try{save({image:await portrait(file),avatar:null})}
    catch(e){setError(e instanceof Error?e.message:'Could not read that image.')}
    finally{setLoading(false)}
  }
  return <section className="leaderProfile"><h3>Leader identity</h3>
    <label>Leader name<input maxLength={40} value={profile.name} placeholder="Leader" disabled={loading} onChange={e=>save({name:e.target.value})}/></label>
    <div className="segmented" role="group" aria-label="Leader avatar">
      <button type="button" disabled={loading} aria-pressed={!profile.image&&!profile.avatar} onClick={()=>{save({avatar:null,image:null});setError('')}}>Default</button>
      {(Object.keys(themes) as Theme[]).map(avatar=><button type="button" key={avatar} title={themes[avatar].label} aria-label={themes[avatar].label}
        aria-pressed={!profile.image&&profile.avatar===avatar} disabled={loading} onClick={()=>{save({avatar,image:null});setError('')}}><LeaderAvatar size={20} profile={{...defaults,avatar}}/></button>)}
    </div>
    <button type="button" className="btn" disabled={loading} onClick={()=>picker.current?.click()}>{loading?'Reading image…':'Choose an image'}</button>
    <input ref={picker} type="file" hidden accept="image/png,image/jpeg,image/webp,image/gif" aria-label="Upload leader avatar" onChange={e=>{
      const file=e.target.files?.[0];e.target.value='';if(file)void upload(file)
    }}/>
    {profile.image&&<span className="leaderImage"><LeaderAvatar profile={profile}/>Custom image</span>}
    {error&&<p className="bad" role="alert">{error}</p>}
  </section>
}
