import {liveStar,readCount} from '../latest-numbers.mjs'
const upstream='https://api.github.com/repos/ashlrai/spool'
const response=(body,status,cache)=>new Response(JSON.stringify(body),{status,headers:{'Content-Type':'application/json; charset=utf-8','X-Content-Type-Options':'nosniff','Cross-Origin-Resource-Policy':'same-origin','Cache-Control':cache?'public, max-age=30, must-revalidate':'no-store','Vercel-CDN-Cache-Control':cache?'public, max-age=60, must-revalidate':'no-store'}})
export function handler(fetcher=fetch,now=Date.now){
  return async function GET(request){
    const url=new URL(request.url)
    if(request.method!=='GET')return response({error:'Method not allowed'},405,false)
    if(url.pathname!=='/api/latest-stars'||url.search)return response({error:'Not found'},404,false)
    try{
      const repo=await readCount(fetcher,upstream)
      if(repo?.full_name!=='ashlrai/spool')return response({error:'Star count unavailable'},503,false)
      const observed_at=new Date(now()).toISOString()
      const star=liveStar({repository:repo.full_name,count:repo.stargazers_count,observed_at},{now:now()})
      if(!star)return response({error:'Star count unavailable'},503,false)
      return response({repository:'ashlrai/spool',...star},200,true)
    }catch{return response({error:'Star count unavailable'},503,false)}
  }
}
export const GET=handler()
