import {MAX_FILE,project,readCount} from '../latest-numbers.mjs'
const upstream='https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.json'
const response=(body,status,cache)=>new Response(JSON.stringify(body),{status,headers:{'Content-Type':'application/json; charset=utf-8','X-Content-Type-Options':'nosniff','Cross-Origin-Resource-Policy':'same-origin','Cache-Control':cache?'public, max-age=30, must-revalidate':'no-store','Vercel-CDN-Cache-Control':cache?'public, max-age=60, must-revalidate':'no-store'}})
export function handler(fetcher=fetch,now=Date.now){
  return async function GET(request){
    const url=new URL(request.url)
    if(request.method!=='GET')return response({error:'Method not allowed'},405,false)
    if(url.pathname!=='/api/latest-numbers'||url.search)return response({error:'Not found'},404,false)
    try{
      const receipt=project(await readCount(fetcher,upstream,{plain:true,most:MAX_FILE}),{now:now()})
      if(!receipt)return response({error:'Count unavailable'},503,false)
      return response(receipt,200,true)
    }catch{return response({error:'Count unavailable'},503,false)}
  }
}
export const GET=handler()
