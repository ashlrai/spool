import { ARRIVES, dye, type Look, type Scene } from './look'
import { factory, paint, picture } from './picture'

/** One sign of the picture, its color and how bright it is, from 0 to 1. */
export type Cell={sign:string;color:string;light:number}
const TURN=2*Math.PI,WOOD='#d9b98c',INK='#f2f4fa',BAD='#ff8d86'
// From little ink to much.
const RAMP="`.,:;-~=+*xo#%&@"
const between=(low:number,at:number,high:number)=>Math.max(low,Math.min(high,at))
const ease=(at:number)=>{const x=between(0,at,1);return x*x*(3-2*x)}

/** The picture in rows of signs that are twice as high as wide. Nothing else goes into it, so a test can compare it. */
export function characters(scene:Scene,now:number,wide:number,high:number):(Cell|undefined)[][]{
  const rows:(Cell|undefined)[][]=Array.from({length:high},()=>Array(wide).fill(undefined))
  const put=(x:number,y:number,sign:string,color:string,light:number)=>{
    x=Math.round(x);y=Math.round(y)
    if(sign!==' '&&x>=0&&x<wide&&y>=0&&y<high)rows[y][x]={sign,color,light}
  }
  const work=scene.threads.filter(t=>t.passed===null),over=scene.threads.filter(t=>t.passed!==null).reverse()
  const middle=Math.round(wide*.54),half=wide*.17,rim=wide*.29,lift=high*.1
  const top=lift+1.4,foot=high-lift-2.6
  // Where the upper disc ends in front of the thread.
  const seen=top+lift+1
  const turn=work.length?now*.16:0
  // Its bands are what is on it: the jobs at work, or else what came out last.
  const on=work.length?work:over.slice(0,3)
  const flange=(y:number,upper:boolean)=>{
    for(let row=Math.ceil(y-lift);row<=y+lift+1.2;row++)for(let x=Math.ceil(middle-rim);x<=middle+rim;x++){
      const u=(x-middle)/rim,v=(row-y)/lift,inside=u*u+v*v<=1
      // Its edge, one sign thick, below what is seen of the round side.
      const side=!inside&&v>0&&u*u+(v-1.1/lift)**2<=1
      if(!inside&&!side)continue
      const far=Math.hypot(u,v),around=Math.atan2(v,u)/TURN-turn
      const hole=inside&&far>.52&&far<.8&&(((around*5)%1+1)%1)<.34
      const light=side?.35+.3*(1-u*u):hole?.12:.62+.3*-u*.7+.12*Math.cos(far*9)
      if(upper&&inside&&far<.2){put(x,row,' ',WOOD,0);rows[row][x]=undefined;continue}
      put(x,row,side?'=':RAMP[Math.round(between(.05,light,1)*(RAMP.length-1))],WOOD,between(.3,light+.15,1))
    }
  }
  flange(foot,false)
  for(let y=Math.ceil(top);y<=foot;y++)for(let x=Math.ceil(middle-half);x<=middle+half;x++){
    const u=(x-middle)/half
    if(Math.abs(u)>1)continue
    const depth=Math.sqrt(1-u*u),around=Math.asin(u)/TURN+turn
    // Each turn of the thread lies a little lower than the last.
    const lies=y+lift*.8*depth,groove=.5+.5*Math.cos((lies/1.9-around)*TURN)
    const light=between(0,(.18+.82*Math.max(0,depth*.8-u*.55))*(.45+.55*groove),1)
    const band=on[between(0,Math.floor((y-seen)/(foot-seen)*on.length),on.length-1)]
    put(x,y,RAMP[Math.round(light*(RAMP.length-1))],band?dye(band.mark):'#aab2cc',.35+.65*light)
  }
  // Threads that run in. Each has its own height at the left and its band on the spool.
  const line=(from:[number,number],to:[number,number],color:string,upTo=1,light=(_:number)=>.8)=>{
    const y=(x:number)=>from[1]+(to[1]-from[1])*ease((x-from[0])/(to[0]-from[0]))
    for(let x=from[0];x<=from[0]+(to[0]-from[0])*upTo;x++){
      const here=Math.round(y(x)),slope=y(x+.5)-y(x-.5)
      put(x,here,slope>.35?'\\':slope<-.35?'/':['-','~','_'][between(0,Math.round((y(x)-here+.5)*2),2)],color,light(x))
      for(let more=here+Math.sign(slope);Math.abs(slope)>1&&Math.abs(more-here)<Math.abs(slope)/2;more+=Math.sign(slope))put(x,more,'|',color,light(x))
    }
  }
  const room=Math.max(1,Math.floor(high-4))
  work.slice(0,room).forEach((t,i,all)=>{
    const from=2+(i+.5)*(high-4)/all.length,to=seen+(i+.5)*(foot-seen)/all.length
    // What it brings runs along it, for as long as its agent works.
    const beads=(x:number)=>((x/9-now*.55+i*.37)%1+1)%1<.22?1:.55
    line([0,from],[Math.ceil(middle-half),to],dye(t.mark),1,beads)
  })
  // What came out hangs on the right, the newest on top: a knot, or a frayed end.
  over.slice(0,Math.floor((high-5)/2)).forEach((t,i)=>{
    const from:[number,number]=[Math.floor(middle+half)+1,top+lift+1],to:[number,number]=[wide-3,3+i*2],upTo=ease((now-t.at)/ARRIVES)
    if(i>0){for(let x=to[0]-3;x<to[0];x++)put(x,to[1],'-',t.passed?dye(t.mark):BAD,.5)}
    else line(from,to,dye(t.mark),upTo)
    if(upTo<1)return
    if(t.passed)put(to[0],to[1],'@',dye(t.mark),1)
    else [[0,0,'<'],[1,-1,'/'],[1,0,'-'],[1,1,'\\']].forEach(([x,y,sign])=>put(to[0]+Number(x),to[1]+Number(y),String(sign),BAD,1))
  })
  flange(top,true)
  if(scene.waits)[...'(!)'].forEach((sign,i)=>put(1+i,0,sign,INK,1))
  return rows
}

const WIDE=7,HIGH=12
const shadowed=(color:string)=>{
  const rgb=color.slice(1).match(/../g)!
  return 'rgb('+rgb.map(c=>Math.round(parseInt(c,16)*.45)).join(',')+')'
}
/** The spool of the terminal, small: `spool activity` draws the large one. */
export const draw:Look=(to,scene,now,w,h,still,dark)=>{
  const wide=Math.floor(w/WIDE),high=Math.floor(h/HIGH),x0=Math.floor((w-wide*WIDE)/2),y0=Math.floor((h-high*HIGH)/2)
  to.clearRect(0,0,w,h)
  const time=still?Math.max(0,...scene.threads.map(t=>t.at))+ARRIVES:now
  if(wide>=50&&high>=14){
    paint(to,picture(factory(scene),time,wide,high),wide,high,w,h,dark)
    if(scene.waits){
      to.font='600 11px ui-monospace,Menlo,Consolas,monospace';to.textAlign='left';to.textBaseline='top'
      to.lineJoin='round';to.lineWidth=2;to.strokeStyle=dark?'#141522':'#f2f4fa'
      to.globalAlpha=.72;to.strokeText('(!)',4,2)
      to.globalAlpha=1;to.fillStyle=dark?'#f2f4fa':'#171a3d';to.fillText('(!)',4,2)
    }
    return
  }
  to.font='600 11px ui-monospace,Menlo,Consolas,monospace';to.textAlign='center';to.textBaseline='middle'
  const rows=characters(scene,time,wide,high)
  // Follow the shape of each sign so it also reads across a change in the wallpaper.
  to.lineJoin='round';to.lineWidth=2;to.strokeStyle=dark?'#141522':'#f2f4fa'
  rows.forEach((row,y)=>row.forEach((cell,x)=>{
    if(!cell)return
    const left=x0+(x+.5)*WIDE,top=y0+(y+.5)*HIGH
    to.globalAlpha=.72;to.strokeText(cell.sign,left,top)
    to.globalAlpha=cell.light;to.fillStyle=dark?cell.color:shadowed(cell.color);to.fillText(cell.sign,left,top)
  }))
  to.globalAlpha=1
}
